// [mi.beads~]'s side of Beads: the engine of the beads~ Pd external (engine.inc, the same
// file without its Pd glue), which runs Beads' Processor (or its synth mode) at the
// quality's own rate and resamples to rpd's.
#include <new>
#include <cstdio>
#define printf(...) ((void)0)
#include "beads/dsp/synth.cc"
#undef printf
#define BEADS_PD_NO_GLUE
#include "engine.inc"

struct BeadsBox {
  Engine e;
};

extern "C" {

void* mi_beads_new(float sr) {
  BeadsBox* b = new (std::nothrow) BeadsBox();
  if (!b) return 0;
  b->e.Init(sr);
  return b;
}

void mi_beads_free(void* p) {
  BeadsBox* b = static_cast<BeadsBox*>(p);
  b->e.Free();
  delete b;
}

void mi_beads_rate(void* p, float sr) { static_cast<BeadsBox*>(p)->e.set_pd_sample_rate(sr); }

// the 12 knobs of enum Param; quality 0..3, synth
void mi_beads_set(void* p, const float* knobs, int quality, int synth) {
  Engine& e = static_cast<BeadsBox*>(p)->e;
  for (int i = 0; i < P_LAST; ++i) e.set_param(Param(i), knobs[i]);
  e.set_media(quality);
  e.set_synth_mode(synth);
}

// the CV jacks (enum CvInput): patched or not, their values
void mi_beads_cv(void* p, int c, int patched, float v) {
  Engine& e = static_cast<BeadsBox*>(p)->e;
  if (patched) e.set_cv(CvInput(c), v); else e.unpatch_cv(CvInput(c));
}

// what: 0 freeze, 1 seed button, 2 seed lock, 3 mono, 4 seed gate (patches it), 5 unpatch seed,
// 6 tap seed, 7 trim, 8 clear, 9 gate output mode
void mi_beads_do(void* p, int what, int v) {
  Engine& e = static_cast<BeadsBox*>(p)->e;
  switch (what) {
    case 0: e.set_freeze(v); break;
    case 1: e.set_seed_button(v); break;
    case 2: e.set_seed_locked(v); break;
    case 3: e.set_mono(v); break;
    case 4: e.set_seed_gate(v); break;
    case 5: e.unpatch_seed(); break;
    case 6: e.tap_seed_button(); break;
    case 7: e.Trim(); break;
    case 8: e.Clear(); break;
    case 9: e.set_gate_output(v); break;
  }
}

float mi_beads_reserve(void* p) { return static_cast<BeadsBox*>(p)->e.overwrite_reserve(); }

void mi_beads_render(void* p, const float* l, const float* r, float* ol, float* orr, int n) {
  static_cast<BeadsBox*>(p)->e.Process(l, r, ol, orr, n);
}

}
