// [mi.rings~]'s side of Rings: the Part (and the easter egg's StringSynthPart) with the
// strummer and the input's noise gate, as rings.cc runs them.
#include <new>
#include <cmath>
#include "rings/dsp/part.h"
#include "rings/dsp/string_synth_part.h"
#include "rings/dsp/strummer.h"

using namespace rings;

struct RingsBox {
  uint16_t reverb[32768];
  Part part;
  StringSynthPart synth;
  Strummer strummer;
  float in[kMaxBlockSize], out[kMaxBlockSize], aux[kMaxBlockSize];
  float in_level;
  int model, poly;
};

struct RingsIn {
  float structure, brightness, damping, position;
  float tonic, note, fm;
  int chord, strum, internal_exciter, internal_strum, internal_note;
  int model, poly;
};

extern "C" {

void* mi_rings_new() {
  RingsBox* b = new (std::nothrow) RingsBox();
  if (!b) return 0;
  b->strummer.Init(0.01f, kSampleRate / kMaxBlockSize);
  b->part.Init(b->reverb);
  b->synth.Init(b->reverb);
  b->in_level = 0.0f;
  b->model = -1;
  b->poly = -1;
  return b;
}

void mi_rings_free(void* p) { delete static_cast<RingsBox*>(p); }

// n (24) frames: in -> out (odd), aux (even)
void mi_rings_render(void* p, const RingsIn* r, const float* in, float* out, float* aux, int n) {
  RingsBox* b = static_cast<RingsBox*>(p);
  const bool egg = r->model >= RESONATOR_MODEL_LAST;
  if (r->model != b->model || r->poly != b->poly) {
    if (egg) {
      b->synth.set_polyphony(r->poly);
      b->synth.set_fx(static_cast<FxType>(r->model - RESONATOR_MODEL_LAST));
    } else {
      b->part.set_polyphony(r->poly);
      b->part.set_model(static_cast<ResonatorModel>(r->model));
    }
    b->model = r->model;
    b->poly = r->poly;
  }
  Patch patch;
  patch.structure = r->structure;
  patch.brightness = r->brightness;
  patch.damping = r->damping;
  patch.position = r->position;
  PerformanceState ps;
  ps.strum = r->strum;
  ps.internal_exciter = r->internal_exciter;
  ps.internal_strum = r->internal_strum;
  ps.internal_note = r->internal_note;
  ps.tonic = r->tonic;
  ps.note = r->note;
  ps.fm = r->fm;
  ps.chord = r->chord;
  if (egg) {
    for (int i = 0; i < n; ++i) b->in[i] = in[i];
    b->strummer.Process(NULL, n, &ps);
    b->synth.Process(ps, patch, b->in, b->out, b->aux, n);
  } else {
    // the noise gate
    const float kThreshold = 0.00003f;
    for (int i = 0; i < n; ++i) {
      float s = in[i];
      float error = s * s - b->in_level;
      b->in_level += error * (error > 0.0f ? 0.1f : 0.0001f);
      float gain = b->in_level <= kThreshold ? (1.0f / kThreshold) * b->in_level : 1.0f;
      b->in[i] = gain * s;
    }
    b->strummer.Process(b->in, n, &ps);
    b->part.Process(ps, patch, b->in, b->out, b->aux, n);
  }
  for (int i = 0; i < n; ++i) {
    out[i] = b->out[i];
    aux[i] = b->aux[i];
  }
}

}
