// [mi.plaits~]'s side of Plaits: a Voice and its 16 kB of RAM, driven a block at a time.
#include <new>
#include "plaits/dsp/voice.h"

using namespace plaits;

struct PlaitsBox {
  Voice voice;
  char ram[16384];
  Patch patch;
  Modulations mod;
  Voice::Frame frames[kMaxBlockSize];
};

struct PlaitsIn {
  float note, harmonics, timbre, morph;
  float fm_amount, timbre_amount, morph_amount;
  float decay, lpg_colour;
  int engine;
  float m_engine, m_note, m_frequency, m_harmonics, m_timbre, m_morph, m_trigger, m_level;
  int frequency_patched, timbre_patched, morph_patched, trigger_patched, level_patched;
};

extern "C" {

void* mi_plaits_new() {
  PlaitsBox* b = new (std::nothrow) PlaitsBox();
  if (!b) return 0;
  stmlib::BufferAllocator allocator(b->ram, sizeof(b->ram));
  b->voice.Init(&allocator);
  return b;
}

void mi_plaits_free(void* p) { delete static_cast<PlaitsBox*>(p); }

// n frames (at most 24) into out, aux (-1 .. 1); returns the engine that played.
int mi_plaits_render(void* p, const PlaitsIn* in, float* out, float* aux, int n) {
  PlaitsBox* b = static_cast<PlaitsBox*>(p);
  Patch& pa = b->patch;
  pa.note = in->note;
  pa.harmonics = in->harmonics;
  pa.timbre = in->timbre;
  pa.morph = in->morph;
  pa.frequency_modulation_amount = in->fm_amount;
  pa.timbre_modulation_amount = in->timbre_amount;
  pa.morph_modulation_amount = in->morph_amount;
  pa.engine = in->engine;
  pa.decay = in->decay;
  pa.lpg_colour = in->lpg_colour;
  Modulations& m = b->mod;
  m.engine = in->m_engine;
  m.note = in->m_note;
  m.frequency = in->m_frequency;
  m.harmonics = in->m_harmonics;
  m.timbre = in->m_timbre;
  m.morph = in->m_morph;
  m.trigger = in->m_trigger;
  m.level = in->m_level;
  m.frequency_patched = in->frequency_patched;
  m.timbre_patched = in->timbre_patched;
  m.morph_patched = in->morph_patched;
  m.trigger_patched = in->trigger_patched;
  m.level_patched = in->level_patched;
  b->voice.Render(pa, m, b->frames, n);
  for (int i = 0; i < n; ++i) {
    out[i] = b->frames[i].out / 32768.0f;
    aux[i] = b->frames[i].aux / 32768.0f;
  }
  return b->voice.active_engine();
}

}
