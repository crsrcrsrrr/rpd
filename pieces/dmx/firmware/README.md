# rpd-dmx firmware (ESP32-S3)

DMX512 out of a MAX485 for rpd's `[dmx]` / `[dmx.grid]`, fed over USB (the S3's own USB
port) or WiFi (Art-Net, so any Art-Net software can drive it too).

## Wiring

| ESP32-S3 | MAX485 | XLR (DMX) |
|---|---|---|
| GPIO17 | DI | |
| GPIO18 | DE and /RE (bridged) | |
| 5V (or 3V3) | VCC | |
| GND | GND | pin 1 |
| | A | pin 3 (Data+) |
| | B | pin 2 (Data-) |

RO is not used.  Put 120 Ω across A/B at the far end of the DMX line, or use the last
fixture's terminator.  Different pins: send `[pins TX EN(` to `[dmx]` (the device keeps them).

## Flash

    arduino-cli compile -b esp32:esp32:esp32s3:CDCOnBoot=cdc pieces/dmx/firmware/rpd-dmx
    arduino-cli upload  -b esp32:esp32:esp32s3:CDCOnBoot=cdc -p /dev/ttyACM0 pieces/dmx/firmware/rpd-dmx

(Arduino IDE: board "ESP32S3 Dev Module", "USB CDC On Boot: Enabled".)  If upload can't
connect, hold BOOT while pressing RESET.

## WiFi

With no network set it opens an access point `rpd-dmx-XXXX` (password `rpddmx512`) at
192.168.4.1: join it and use `[dmx artnet 192.168.4.1]`.  To join your network instead,
send `[wifi NETWORK PASSWORD(` to `[dmx]` over USB; `[print(` shows the address it got.
If the network can't be joined for 20 s the access point opens as well.

Over the network the device listens to Art-Net universe 0 (`[universe n(` changes it) and
answers ArtPoll, so `[devices(` finds it.  USB and Art-Net can be used at once: the last
packet wins.
