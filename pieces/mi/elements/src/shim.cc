// [mi.elements~]'s side of Elements: the Part with its reverb RAM and the inputs' noise
// gates, as elements.cc runs it.
#include <new>
#include "elements/dsp/part.h"

using namespace elements;

struct ElementsBox {
  uint16_t reverb[32768];
  Part part;
  float blow[kMaxBlockSize], strike[kMaxBlockSize], out[kMaxBlockSize], aux[kMaxBlockSize];
  float blow_level, strike_level;
};

struct ElementsIn {
  float contour, bow, blow, strike;
  float bow_timbre, blow_meta, blow_timbre, strike_meta, strike_timbre;
  float geometry, brightness, damping, position, space;
  float note, modulation, strength;
  int gate, model, easter_egg;
};

static inline void gate(const float* in, float* out, float* level, int n) {
  const float kThreshold = 0.0001f;
  for (int i = 0; i < n; ++i) {
    float s = in[i];
    float error = s * s - *level;
    *level += error * (error > 0.0f ? 0.1f : 0.0001f);
    float g = *level <= kThreshold ? (1.0f / kThreshold) * *level : 1.0f;
    out[i] = g * s;
  }
}

extern "C" {

void* mi_elements_new() {
  ElementsBox* b = new (std::nothrow) ElementsBox();
  if (!b) return 0;
  b->part.Init(b->reverb);
  uint32_t seed[3] = { 0x2b2e3a1f, 0x0042cafe, 0x13371337 };
  b->part.Seed(seed, 3);
  b->blow_level = b->strike_level = 0.0f;
  return b;
}

void mi_elements_free(void* p) { delete static_cast<ElementsBox*>(p); }

void mi_elements_render(void* p, const ElementsIn* e, const float* blow, const float* strike,
                        float* out, float* aux, int n) {
  ElementsBox* b = static_cast<ElementsBox*>(p);
  Patch* pa = b->part.mutable_patch();
  pa->exciter_envelope_shape = e->contour;
  pa->exciter_bow_level = e->bow;
  pa->exciter_blow_level = e->blow;
  pa->exciter_strike_level = e->strike;
  pa->exciter_bow_timbre = e->bow_timbre;
  pa->exciter_blow_meta = e->blow_meta;
  pa->exciter_blow_timbre = e->blow_timbre;
  pa->exciter_strike_meta = e->strike_meta;
  pa->exciter_strike_timbre = e->strike_timbre;
  pa->resonator_geometry = e->geometry;
  pa->resonator_brightness = e->brightness;
  pa->resonator_damping = e->damping;
  pa->resonator_position = e->position;
  pa->space = e->space;
  b->part.set_resonator_model(static_cast<ResonatorModel>(e->model));
  b->part.set_easter_egg(e->easter_egg);
  PerformanceState s;
  s.gate = e->gate;
  s.note = e->note;
  s.modulation = e->modulation;
  s.strength = e->strength;
  gate(blow, b->blow, &b->blow_level, n);
  gate(strike, b->strike, &b->strike_level, n);
  b->part.Process(s, b->blow, b->strike, b->out, b->aux, n);
  for (int i = 0; i < n; ++i) {
    out[i] = b->out[i];
    aux[i] = b->aux[i];
  }
}

}
