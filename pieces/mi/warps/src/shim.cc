// [mi.warps~]'s side of Warps: the Modulator at 96 kHz, a block of 60 at a time, its two
// audio inputs and outputs as 16-bit frames as the codec gives them.
#include <new>
#include "warps/dsp/modulator.h"

using namespace warps;

struct WarpsBox {
  Modulator m;
  ShortFrame in[kMaxBlockSize], out[kMaxBlockSize];
};

struct WarpsIn {
  float drive1, drive2, algorithm, parameter;
  float shift_pot, shift_cv, phase_shift, note;
  int carrier_shape, easter_egg;
};

static inline short to16(float x) {
  x *= 32768.0f;
  if (x > 32767.0f) x = 32767.0f;
  if (x < -32768.0f) x = -32768.0f;
  return static_cast<short>(x);
}

extern "C" {

void* mi_warps_new() {
  WarpsBox* b = new (std::nothrow) WarpsBox();
  if (!b) return 0;
  b->m.Init(96000.0f);
  return b;
}

void mi_warps_free(void* p) { delete static_cast<WarpsBox*>(p); }

void mi_warps_render(void* p, const WarpsIn* w, const float* carrier, const float* modulator,
                     float* out, float* aux, int n) {
  WarpsBox* b = static_cast<WarpsBox*>(p);
  Parameters* pa = b->m.mutable_parameters();
  pa->channel_drive[0] = w->drive1;
  pa->channel_drive[1] = w->drive2;
  pa->modulation_algorithm = w->algorithm;
  pa->modulation_parameter = w->parameter;
  pa->frequency_shift_pot = w->shift_pot;
  pa->frequency_shift_cv = w->shift_cv;
  pa->phase_shift = w->phase_shift;
  pa->note = w->note;
  pa->carrier_shape = w->carrier_shape;
  b->m.set_easter_egg(w->easter_egg);
  for (int i = 0; i < n; ++i) {
    b->in[i].l = to16(carrier[i]);
    b->in[i].r = to16(modulator[i]);
  }
  b->m.Process(b->in, b->out, n);
  for (int i = 0; i < n; ++i) {
    out[i] = b->out[i].l / 32768.0f;
    aux[i] = b->out[i].r / 32768.0f;
  }
}

}
