// rpd-dmx: ESP32-S3 firmware for rpd's [dmx] / [dmx.grid] pieces.
//
// DMX512 out of a MAX485 (or any RS485 driver), fed by rpd over USB (native USB CDC)
// or over WiFi (Art-Net).  Whatever came last wins; both can be used at once.
//
// Wiring (defaults; change with the piece's `pins` message):
//   GPIO17 -> MAX485 DI        GPIO18 -> MAX485 DE and /RE (tied together)
//   MAX485 A -> XLR pin 3 (Data+), B -> XLR pin 2 (Data-), GND -> XLR pin 1
//
// Build (Arduino IDE: board "ESP32S3 Dev Module", USB CDC On Boot "Enabled"):
//   arduino-cli compile -b esp32:esp32:esp32s3:CDCOnBoot=cdc pieces/dmx/firmware/rpd-dmx
//   arduino-cli upload  -b esp32:esp32:esp32s3:CDCOnBoot=cdc -p /dev/ttyACM0 pieces/dmx/firmware/rpd-dmx
//
// USB protocol (both ways): packets delimited by 0x7E; inside, 0x7E / 0x7D are sent as
// 0x7D, b ^ 0x20.  A packet is: type, payload, CRC-16/CCITT (0x1021, init 0xFFFF) of
// type + payload, low byte first.  rpd -> device:
//   'R' start(u16) values...   channels start+1.. (start 0-based)
//   'B'                        blackout (all channels 0)
//   'P'                        ping: answered with 'S'
//   'C' universe(u16) channels(u16) failsafe(u8: 0 hold, 1 black) timeout(u16 ms)
//                              saved; failsafe acts when nothing arrived for `timeout`
//   'I' tx(u8) en(u8)          pins, saved, restarts
//   'W' ssid\0 pass\0          WiFi to join, saved ("" ssid: access point only)
//   'A' pass\0                 the access point's password (8+ chars), saved
//   'N' name\0                 the node's name (Art-Net, access point), saved
// device -> rpd:
//   'S' status (see sendStatus)    'L' text (a log line)
// All u16 are little endian.

#include <WiFi.h>
#include <WiFiUdp.h>
#include <Preferences.h>
#include "driver/uart.h"
#include "esp_rom_sys.h"

#define FW_VERSION 1
#define DMX_UART UART_NUM_1
#define ARTNET_PORT 6454

static Preferences prefs;
static WiFiUDP udp;

// settings (saved in flash)
static uint16_t universe = 0;      // Art-Net port address (15 bits)
static uint16_t channels = 512;    // slots sent per frame (24..512)
static uint8_t failsafe = 0;       // 0 hold the last values, 1 go black
static uint16_t timeoutMs = 0;     // 0: never
static uint8_t txPin = 17, enPin = 18;
static String ssid, pass, apPass = "rpddmx512", name = "rpd-dmx";

// the universe: written by loop(), read by the DMX task
static portMUX_TYPE mux = portMUX_INITIALIZER_UNLOCKED;
static uint8_t live[513];          // [0] = start code 0
static volatile uint32_t lastRx = 0;

// counters for the status
static volatile uint32_t framesOut = 0;
static uint32_t usbPackets = 0, badPackets = 0, artPackets = 0;
static volatile uint16_t fps10 = 0;

// ---------------------------------------------------------------- DMX out

static void dmxTask(void*) {
  static uint8_t out[513];
  uint32_t t0 = millis(), n0 = 0;
  for (;;) {
    uint16_t n;
    portENTER_CRITICAL(&mux);
    n = channels;
    if (failsafe == 1 && timeoutMs && millis() - lastRx > timeoutMs) memset(live + 1, 0, 512);
    memcpy(out, live, n + 1);
    portEXIT_CRITICAL(&mux);
    out[0] = 0;
    uart_wait_tx_done(DMX_UART, pdMS_TO_TICKS(100));
    // break (>= 92 us low) and mark after break (>= 12 us high)
    uart_set_line_inverse(DMX_UART, UART_SIGNAL_TXD_INV);
    esp_rom_delay_us(120);
    uart_set_line_inverse(DMX_UART, UART_SIGNAL_INV_DISABLE);
    esp_rom_delay_us(16);
    uart_write_bytes(DMX_UART, (const char*)out, n + 1);
    framesOut++;
    uint32_t t = millis();
    if (t - t0 >= 1000) {
      fps10 = (uint16_t)((framesOut - n0) * 10000UL / (t - t0));
      t0 = t;
      n0 = framesOut;
    }
    // short frames would come faster than fixtures like: keep >= ~1.2 ms between them
    if (n < 64) vTaskDelay(1);
  }
}

static void dmxBegin() {
  uart_config_t c = {};
  c.baud_rate = 250000;
  c.data_bits = UART_DATA_8_BITS;
  c.parity = UART_PARITY_DISABLE;
  c.stop_bits = UART_STOP_BITS_2;
  c.flow_ctrl = UART_HW_FLOWCTRL_DISABLE;
  c.source_clk = UART_SCLK_DEFAULT;
  uart_driver_install(DMX_UART, 1024, 1024, 0, NULL, 0);
  uart_param_config(DMX_UART, &c);
  uart_set_pin(DMX_UART, txPin, UART_PIN_NO_CHANGE, UART_PIN_NO_CHANGE, UART_PIN_NO_CHANGE);
  pinMode(enPin, OUTPUT);
  digitalWrite(enPin, HIGH);  // driver always on: we only send
  xTaskCreatePinnedToCore(dmxTask, "dmx", 4096, NULL, 20, NULL, 1);
}

static void setChannels(uint16_t start, const uint8_t* v, uint16_t n) {
  if (start >= 512) return;
  if (n > 512 - start) n = 512 - start;
  portENTER_CRITICAL(&mux);
  memcpy(live + 1 + start, v, n);
  lastRx = millis();
  portEXIT_CRITICAL(&mux);
}

// ---------------------------------------------------------------- USB link

static uint16_t crc16(const uint8_t* p, size_t n) {
  uint16_t c = 0xFFFF;
  while (n--) {
    c ^= (uint16_t)(*p++) << 8;
    for (int i = 0; i < 8; i++) c = c & 0x8000 ? (c << 1) ^ 0x1021 : c << 1;
  }
  return c;
}

static void sendPacket(uint8_t type, const uint8_t* p, size_t n) {
  static uint8_t buf[2 * 300 + 8];
  uint8_t body[300];
  if (n > sizeof body - 3) n = sizeof body - 3;
  body[0] = type;
  memcpy(body + 1, p, n);
  uint16_t c = crc16(body, n + 1);
  body[n + 1] = c & 0xFF;
  body[n + 2] = c >> 8;
  size_t k = 0;
  buf[k++] = 0x7E;
  for (size_t i = 0; i < n + 3; i++) {
    uint8_t b = body[i];
    if (b == 0x7E || b == 0x7D) {
      buf[k++] = 0x7D;
      buf[k++] = b ^ 0x20;
    } else buf[k++] = b;
  }
  buf[k++] = 0x7E;
  if (Serial) Serial.write(buf, k);  // only while rpd has the port open
}

static void logLine(const String& s) {
  sendPacket('L', (const uint8_t*)s.c_str(), s.length());
}

static void put16(uint8_t* p, uint16_t v) {
  p[0] = v & 0xFF;
  p[1] = v >> 8;
}
static void put32(uint8_t* p, uint32_t v) {
  for (int i = 0; i < 4; i++) p[i] = v >> (8 * i);
}
static uint16_t get16(const uint8_t* p) {
  return p[0] | (p[1] << 8);
}

// 'S': version, flags (1 station connected, 2 access point on), fps*10, frames out,
// usb packets, bad packets, art-net packets, ip[4], universe, channels, failsafe,
// timeout, tx pin, en pin, then name\0 ssid\0
static void sendStatus() {
  uint8_t p[256];
  memset(p, 0, sizeof p);
  bool sta = WiFi.status() == WL_CONNECTED;
  bool ap = WiFi.getMode() & WIFI_AP;
  IPAddress ip = sta ? WiFi.localIP() : ap ? WiFi.softAPIP() : IPAddress(0, 0, 0, 0);
  p[0] = FW_VERSION;
  p[1] = (sta ? 1 : 0) | (ap ? 2 : 0);
  put16(p + 2, fps10);
  put32(p + 4, framesOut);
  put32(p + 8, usbPackets);
  put32(p + 12, badPackets);
  put32(p + 16, artPackets);
  for (int i = 0; i < 4; i++) p[20 + i] = ip[i];
  put16(p + 24, universe);
  put16(p + 26, channels);
  p[28] = failsafe;
  put16(p + 29, timeoutMs);
  p[31] = txPin;
  p[32] = enPin;
  size_t k = 33;
  for (const String* s : { &name, &ssid }) {
    size_t n = min((size_t)s->length(), (size_t)60);
    memcpy(p + k, s->c_str(), n);
    k += n + 1;
  }
  sendPacket('S', p, k);
}

static void startWifi();

static void handlePacket(uint8_t* b, size_t n) {
  if (n < 3 || crc16(b, n - 2) != get16(b + n - 2)) {
    badPackets++;
    return;
  }
  usbPackets++;
  uint8_t* p = b + 1;
  size_t len = n - 3;
  switch (b[0]) {
    case 'R':
      if (len >= 2) setChannels(get16(p), p + 2, len - 2);
      break;
    case 'B':
      portENTER_CRITICAL(&mux);
      memset(live + 1, 0, 512);
      lastRx = millis();
      portEXIT_CRITICAL(&mux);
      break;
    case 'P':
      sendStatus();
      break;
    case 'C':
      if (len >= 7) {
        universe = get16(p) & 0x7FFF;
        channels = constrain(get16(p + 2), 24, 512);
        failsafe = p[4] ? 1 : 0;
        timeoutMs = get16(p + 5);
        prefs.putUShort("uni", universe);
        prefs.putUShort("ch", channels);
        prefs.putUChar("fs", failsafe);
        prefs.putUShort("to", timeoutMs);
        sendStatus();
      }
      break;
    case 'I':
      if (len >= 2 && p[0] < 49 && p[1] < 49 && p[0] != p[1]) {
        prefs.putUChar("tx", p[0]);
        prefs.putUChar("en", p[1]);
        logLine("pins saved, restarting");
        Serial.flush();
        delay(100);
        ESP.restart();
      }
      break;
    case 'W':
    case 'A':
    case 'N': {
      // NUL-separated strings
      String s[2];
      size_t i = 0;
      for (int k = 0; k < 2 && i < len; k++) {
        while (i < len && p[i]) s[k] += (char)p[i++];
        i++;
      }
      if (b[0] == 'W') {
        ssid = s[0];
        pass = s[1];
        prefs.putString("ssid", ssid);
        prefs.putString("pass", pass);
      } else if (b[0] == 'A') {
        if (s[0].length() < 8) {
          logLine("access point password needs 8 or more characters");
          break;
        }
        apPass = s[0];
        prefs.putString("appass", apPass);
      } else {
        if (!s[0].length()) break;
        name = s[0].substring(0, 17);
        prefs.putString("name", name);
      }
      startWifi();
      sendStatus();
      break;
    }
  }
}

static void pollUsb() {
  static uint8_t pk[600];
  static size_t n = 0;
  static bool esc = false, over = false;
  while (Serial.available() > 0) {
    int c = Serial.read();
    if (c < 0) break;
    if (c == 0x7E) {
      if (n && !over) handlePacket(pk, n);
      n = 0;
      esc = over = false;
    } else if (c == 0x7D) esc = true;
    else {
      if (esc) c ^= 0x20;
      esc = false;
      if (n < sizeof pk) pk[n++] = c;
      else over = true;
    }
  }
}

// ---------------------------------------------------------------- WiFi + Art-Net

static uint32_t staSince = 0;

static String apName() {
  uint8_t m[6];
  WiFi.macAddress(m);
  char b[40];
  snprintf(b, sizeof b, "%s-%02X%02X", name.c_str(), m[4], m[5]);
  return b;
}

static void startAp() {
  WiFi.mode(ssid.length() ? WIFI_AP_STA : WIFI_AP);
  WiFi.softAP(apName().c_str(), apPass.c_str());
  logLine("access point " + apName() + " at " + WiFi.softAPIP().toString());
}

static void startWifi() {
  WiFi.disconnect(true);
  WiFi.softAPdisconnect(true);
  WiFi.setHostname(name.c_str());
  if (ssid.length()) {
    WiFi.mode(WIFI_STA);
    WiFi.setSleep(false);  // lower latency
    WiFi.begin(ssid.c_str(), pass.c_str());
    staSince = millis();
  } else {
    startAp();
  }
  udp.stop();
  udp.begin(ARTNET_PORT);
}

static void pollReply(IPAddress to, uint16_t port) {
  uint8_t r[239];
  memset(r, 0, sizeof r);
  memcpy(r, "Art-Net", 8);
  r[8] = 0x00;
  r[9] = 0x21;
  bool sta = WiFi.status() == WL_CONNECTED;
  IPAddress ip = sta ? WiFi.localIP() : WiFi.softAPIP();
  for (int i = 0; i < 4; i++) r[10 + i] = ip[i], r[207 + i] = ip[i];
  r[14] = 0x36;
  r[15] = 0x19;
  r[17] = FW_VERSION;
  r[18] = (universe >> 8) & 0x7F;
  r[19] = (universe >> 4) & 0x0F;
  r[23] = 0xD0;  // indicators normal, set by network
  strncpy((char*)r + 26, name.c_str(), 17);
  snprintf((char*)r + 44, 64, "%s (rpd-dmx %d)", name.c_str(), FW_VERSION);
  snprintf((char*)r + 108, 64, "#0001 [%04u] %u.%u fps", (unsigned)artPackets % 10000, fps10 / 10, fps10 % 10);
  r[173] = 1;      // one port
  r[174] = 0x80;   // it outputs DMX512
  r[182] = 0x80;   // and is sending
  r[190] = universe & 0x0F;
  WiFi.macAddress(r + 201);
  r[211] = 1;
  r[212] = 0x08;   // 15-bit port addresses
  udp.beginPacket(to, port);
  udp.write(r, sizeof r);
  udp.endPacket();
}

static void pollUdp() {
  static uint8_t b[600];
  for (int k = 0; k < 8; k++) {
    int n = udp.parsePacket();
    if (n <= 0) return;
    n = udp.read(b, sizeof b);
    if (n < 12 || memcmp(b, "Art-Net", 8)) continue;
    uint16_t op = b[8] | (b[9] << 8);
    if (op == 0x5000 && n >= 18) {
      uint16_t port = b[14] | ((b[15] & 0x7F) << 8);
      uint16_t len = (b[16] << 8) | b[17];
      if (port != universe) continue;
      if (len > n - 18) len = n - 18;
      artPackets++;
      setChannels(0, b + 18, len);
    } else if (op == 0x2000) {
      pollReply(udp.remoteIP(), udp.remotePort());
      if (udp.remotePort() != ARTNET_PORT) pollReply(udp.remoteIP(), ARTNET_PORT);
    }
  }
}

static void onWifi(WiFiEvent_t e) {
  if (e == ARDUINO_EVENT_WIFI_STA_GOT_IP) logLine("wifi " + ssid + " " + WiFi.localIP().toString());
  else if (e == ARDUINO_EVENT_WIFI_STA_DISCONNECTED && staSince == 0) staSince = millis();
}

// ---------------------------------------------------------------- main

void setup() {
  Serial.begin(115200);
  Serial.setTxTimeoutMs(0);  // never block when rpd isn't reading
  prefs.begin("rpd-dmx", false);
  universe = prefs.getUShort("uni", 0);
  channels = constrain(prefs.getUShort("ch", 512), 24, 512);
  failsafe = prefs.getUChar("fs", 0);
  timeoutMs = prefs.getUShort("to", 0);
  txPin = prefs.getUChar("tx", 17);
  enPin = prefs.getUChar("en", 18);
  ssid = prefs.getString("ssid", "");
  pass = prefs.getString("pass", "");
  apPass = prefs.getString("appass", "rpddmx512");
  name = prefs.getString("name", "rpd-dmx");
  memset(live, 0, sizeof live);
  dmxBegin();
  WiFi.onEvent(onWifi);
  startWifi();
}

void loop() {
  pollUsb();
  pollUdp();
  // a network that can't be joined: open the access point too (keep trying the network)
  if (ssid.length() && WiFi.status() != WL_CONNECTED && !(WiFi.getMode() & WIFI_AP)) {
    if (staSince && millis() - staSince > 20000) startAp();
  }
  if (WiFi.status() == WL_CONNECTED) staSince = 0;
  delay(1);
}
