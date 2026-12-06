// [mi.tides2~]'s side of Tides 2: the engine of the tides2~ Pd external (engine.inc, the
// same file without its Pd glue), run at the hardware's 62.5 kHz in blocks of 8.
#define TIDES_PD_NO_GLUE
#include <new>
#include "engine.inc"

struct Tides2Box {
  Engine e;
};

extern "C" {

void* mi_tides2_new() {
  Tides2Box* b = new (std::nothrow) Tides2Box();
  if (!b) return 0;
  b->e.Init(kHardwareSampleRate);
  return b;
}

void mi_tides2_free(void* p) { delete static_cast<Tides2Box*>(p); }

// knobs: the 10 of enum Knob; mode, range, output
void mi_tides2_set(void* p, const float* knobs, int mode, int range, int output) {
  Engine& e = static_cast<Tides2Box*>(p)->e;
  for (int i = 0; i < K_LAST; ++i) e.set_knob(Knob(i), knobs[i]);
  e.set_ramp_mode(mode);
  e.set_range(range);
  e.set_output_mode(output);
}

void mi_tides2_trigger(void* p) { static_cast<Tides2Box*>(p)->e.Trigger(); }
void mi_tides2_reset(void* p) { static_cast<Tides2Box*>(p)->e.Reset(); }
void mi_tides2_unpatch(void* p, int jack) { static_cast<Tides2Box*>(p)->e.set_patched(Jack(jack), false); }

// ins: trig clock v/oct fm shape slope smooth shift (n each); outs: 4 x n
void mi_tides2_render(void* p, const float* const* ins, float** outs, int n) {
  Engine& e = static_cast<Tides2Box*>(p)->e;
  Inputs in;
  in.trig = ins[0];
  in.clock = ins[1];
  in.v_oct = ins[2];
  in.fm = ins[3];
  for (int i = 0; i < 4; ++i) in.cv[i] = ins[4 + i];
  e.Process(in, outs, n);
}

}
