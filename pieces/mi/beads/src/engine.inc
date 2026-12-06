// [beads~] -- Pure Data port of Mutable Instruments Beads.
//
// The original DSP code (beads/dsp) is used unchanged. Like the hardware, it
// runs at the sample rate tied to the quality setting (24, 32 or 48 kHz, in
// blocks of 1/4000th of a second). The audio is resampled to and from Pd's
// sample rate.
//
// Original code copyright 2017 Emilie Gillet, MIT license.

#include <algorithm>
#include <cmath>
#include <cstring>

#ifndef BEADS_PD_NO_GLUE
#include "m_pd.h"
#endif

#include "stmlib/dsp/dsp.h"

#include "beads/dsp/processor.h"
#include "beads/dsp/synth.h"

#include "resampler.h"

using namespace beads;
using namespace beads_pd;
using stmlib::GateFlags;

namespace {

const int kBlockRate = 4000;
const int kMaxBlockSize = 16;  // >= 48000 / kBlockRate
const float kPotSmoothing = 0.05f;  // Same as the hardware pot filters.
const float kFadeInTime = 0.02f;  // Seconds, after a reconfiguration.
const float kTriggerDuration = 0.005f;  // Seconds, for trig/bang.

// Sizes match the hardware memory layout.
const size_t kDelayMemorySize = 768 * 1024;
const size_t kReverbMemorySize = 32768;

enum Param {
  P_TIME, P_SIZE, P_SHAPE, P_PITCH,
  P_TIME_AMT, P_SIZE_AMT, P_SHAPE_AMT, P_PITCH_AMT,
  P_DENSITY, P_FEEDBACK, P_DRY_WET, P_REVERB,
  P_LAST
};

enum CvInput {
  CV_TIME, CV_SIZE, CV_SHAPE, CV_PITCH, CV_DENSITY, CV_LAST
};

class Engine {
 public:
  void Init(float pd_sample_rate) {
    delay_memory_ = new uint8_t[kDelayMemorySize];
    reverb_memory_ = new uint16_t[kReverbMemorySize];
    synth_reverb_memory_ = new uint16_t[kReverbMemorySize];
    std::fill(&delay_memory_[0], &delay_memory_[kDelayMemorySize], 0);
    std::fill(&reverb_memory_[0], &reverb_memory_[kReverbMemorySize], 0);
    std::fill(
        &synth_reverb_memory_[0],
        &synth_reverb_memory_[kReverbMemorySize], 0);

    uint8_t* buffers[3];
    buffers[0] = delay_memory_;
    buffers[1] = delay_memory_ + 256 * 1024;
    buffers[2] = delay_memory_ + 512 * 1024;
    processor_.Init(buffers, reverb_memory_);
    synth_.Init(synth_reverb_memory_);

    // Default "knob" positions.
    float defaults[P_LAST] = {
      0.5f, 0.5f, 0.5f, 0.0f,  // time, size, shape, pitch (semitones)
      0.0f, 0.0f, 0.0f, 0.0f,  // attenuverters
      0.3f, 0.0f, 0.5f, 0.0f   // density, feedback, dry/wet, reverb
    };
    for (int i = 0; i < P_LAST; ++i) {
      target_[i] = value_[i] = defaults[i];
    }
    for (int i = 0; i < CV_LAST; ++i) {
      cv_[i] = 0.0f;
      cv_patched_[i] = false;
    }

    freeze_ = false;
    seed_button_ = false;
    seed_locked_ = false;
    seed_tap_blocks_ = 0;
    seed_patched_ = false;
    seed_gate_ = false;
    seed_trigger_samples_ = 0;
    previous_seed_ = stmlib::GATE_FLAG_LOW;

    media_ = Processor::MEDIA_DIGITAL;
    mono_ = false;
    synth_mode_ = false;
    gate_output_ = false;
    input_gain_ = 1.0f;
    soft_clipping_amount_ = 0.0f;
    trim_ = false;

    pd_sample_rate_ = pd_sample_rate > 0.0f ? pd_sample_rate : 48000.0f;
    internal_sample_rate_ = 48000.0f;
    reconfigure_ = true;
  }

  void Free() {
    delete[] delay_memory_;
    delete[] reverb_memory_;
    delete[] synth_reverb_memory_;
  }

  void set_pd_sample_rate(float sr) {
    if (sr > 0.0f && sr != pd_sample_rate_) {
      pd_sample_rate_ = sr;
      reconfigure_ = true;
    }
  }

  void set_param(Param p, float v) { target_[p] = v; }
  void set_cv(CvInput c, float v) { cv_[c] = v; cv_patched_[c] = true; }
  void unpatch_cv(CvInput c) { cv_[c] = 0.0f; cv_patched_[c] = false; }

  void set_freeze(bool f) { freeze_ = f; }
  void set_seed_button(bool b) { seed_button_ = b; }
  void tap_seed_button() { seed_tap_blocks_ = int(kTriggerDuration * kBlockRate); }
  void set_seed_locked(bool l) { seed_locked_ = l; }
  void set_seed_gate(bool g) { seed_patched_ = true; seed_gate_ = g; }
  void trigger_seed() {
    seed_patched_ = true;
    seed_trigger_samples_ = int(kTriggerDuration * internal_sample_rate_);
  }
  void unpatch_seed() {
    seed_patched_ = false;
    seed_gate_ = false;
    seed_trigger_samples_ = 0;
  }

  void set_media(int media) {
    CONSTRAIN(media, 0, 3);
    if (Processor::Media(media) != media_) {
      media_ = Processor::Media(media);
      reconfigure_ = true;
    }
  }
  void set_mono(bool mono) {
    if (mono != mono_) { mono_ = mono; reconfigure_ = true; }
  }
  void set_synth_mode(bool s) {
    if (s != synth_mode_) { synth_mode_ = s; reconfigure_ = true; }
  }
  void set_gate_output(bool g) { gate_output_ = g; }
  void set_input_gain(float g) { input_gain_ = std::max(g, 0.0f); }
  void Trim() { trim_ = true; }
  void Clear() { reconfigure_ = true; }

  float overwrite_reserve() const {
    return synth_mode_ ? 1.0f : processor_.overwrite_reserve();
  }

  void Process(
      const float* in_l, const float* in_r,
      float* out_l, float* out_r,
      int n) {
    if (reconfigure_) {
      Configure();
    }
    for (int i = 0; i < n; ++i) {
      // Pd rate -> internal rate.
      FloatFrame f;
      f.l = in_l[i];
      f.r = in_r[i];
      f = in_filter_.Process(f);
      in_interpolator_.Push(f);
      while (in_interpolator_.phase_ < 1.0) {
        in_fifo_.Push(in_interpolator_.Read());
        in_interpolator_.phase_ += in_interpolator_.step_;
        if (in_fifo_.size() >= block_size_) {
          RenderBlock();
        }
      }
      in_interpolator_.phase_ -= 1.0;

      // Internal rate -> Pd rate.
      while (out_interpolator_.phase_ >= 1.0) {
        out_interpolator_.phase_ -= 1.0;
        FloatFrame o;
        if (out_fifo_.size()) {
          o = out_fifo_.Pop();
        } else {
          o = 0.0f;
        }
        out_interpolator_.Push(out_decimation_filter_.Process(o));
      }
      FloatFrame o = out_filter_.Process(out_interpolator_.Read());
      out_interpolator_.phase_ += out_interpolator_.step_;
      out_l[i] = o.l;
      out_r[i] = o.r;
    }
  }

 private:
  void Configure() {
    reconfigure_ = false;

    if (synth_mode_) {
      internal_sample_rate_ = 48000.0f;
    } else {
      processor_.Configure(media_, mono_);
      internal_sample_rate_ = processor_.sample_rate();
    }
    block_size_ = int(internal_sample_rate_) / kBlockRate;

    const float r = internal_sample_rate_ / pd_sample_rate_;
    in_interpolator_.Init(1.0 / r);
    out_interpolator_.Init(r);
    out_interpolator_.phase_ = 1.0;

    // Low-pass on whichever side runs at the higher sample rate.
    in_filter_.Init(r < 1.0f ? 0.45f * r : 0.5f);
    out_filter_.Init(r < 1.0f ? 0.45f * r : 0.5f);
    out_decimation_filter_.Init(r > 1.0f ? 0.45f / r : 0.5f);

    in_fifo_.Init();
    out_fifo_.Init();
    // Pre-fill the output FIFO so it never runs dry.
    FloatFrame zero;
    zero = 0.0f;
    for (int i = 0; i < block_size_ + 4; ++i) {
      out_fifo_.Push(zero);
    }

    fade_ = 0.0f;
    fade_increment_ = 1.0f / (kFadeInTime * internal_sample_rate_);
    seed_trigger_samples_ = 0;
  }

  void RenderBlock() {
    const size_t size = std::min(block_size_, kMaxBlockSize);
    FloatFrame* in = in_fifo_.read_ptr();
    FloatFrame input[kMaxBlockSize];
    FloatFrame output[kMaxBlockSize];
    bool freeze[kMaxBlockSize];
    GateFlags seed[kMaxBlockSize];

    for (int i = 0; i < P_LAST; ++i) {
      ONE_POLE(value_[i], target_[i], kPotSmoothing);
    }

    // Input gain and soft clipping, as done by GainControl on the hardware.
    float soft_clipping = 0.0f;
    if (media_ == Processor::MEDIA_DIRTY_TAPE) {
      soft_clipping = 1.0f;
    } else if (media_ == Processor::MEDIA_CLEAN_TAPE) {
      soft_clipping = 2.0f * (input_gain_ - 0.75f);
      CONSTRAIN(soft_clipping, 0.0f, 1.0f);
    }
    stmlib::ParameterInterpolator soft_clipping_modulation(
        &soft_clipping_amount_, soft_clipping, size);
    for (size_t i = 0; i < size; ++i) {
      float l = in[i].l * input_gain_;
      float r = in[i].r * input_gain_;
      const float amount = soft_clipping_modulation.Next();
      const float bias = 0.05f;
      const float sl = (1.0f - bias) * stmlib::SoftClip(l + bias) - bias;
      const float sr = (1.0f - bias) * stmlib::SoftClip(r + bias) - bias;
      CONSTRAIN(l, -1.0f, 1.0f);
      CONSTRAIN(r, -1.0f, 1.0f);
      input[i].l = stmlib::Crossfade(l, sl, amount);
      input[i].r = stmlib::Crossfade(r, sr, amount);
    }
    in_fifo_.Skip(size);

    // Gates.
    for (size_t i = 0; i < size; ++i) {
      freeze[i] = freeze_;
    }
    GateFlags* seed_input = NULL;
    if (seed_patched_) {
      for (size_t i = 0; i < size && i < size_t(kMaxBlockSize); ++i) {
        bool high = seed_gate_ || seed_trigger_samples_ > 0;
        if (seed_trigger_samples_ > 0) {
          --seed_trigger_samples_;
        }
        previous_seed_ = seed[i] = stmlib::ExtractGateFlags(
            previous_seed_, high);
      }
      seed_input = seed;
    } else {
      previous_seed_ = stmlib::GATE_FLAG_LOW;
    }
    bool button = seed_button_ || seed_tap_blocks_ > 0;
    if (seed_tap_blocks_ > 0) {
      --seed_tap_blocks_;
    }
    SeedButtonState seed_button_state = seed_locked_
        ? SEED_BUTTON_STATE_LOCKED
        : (button ? SEED_BUTTON_STATE_ON : SEED_BUTTON_STATE_OFF);

    // Parameters.
    Parameters p;
    FillParameter(&p.time, P_TIME, P_TIME_AMT, CV_TIME);
    FillParameter(&p.size, P_SIZE, P_SIZE_AMT, CV_SIZE);
    FillParameter(&p.shape, P_SHAPE, P_SHAPE_AMT, CV_SHAPE);
    FillParameter(&p.pitch, P_PITCH, P_PITCH_AMT, CV_PITCH);
    CONSTRAIN(p.time.base, 0.0f, 1.0f);
    CONSTRAIN(p.size.base, 0.0f, 1.0f);
    CONSTRAIN(p.shape.base, 0.0f, 1.0f);
    CONSTRAIN(p.pitch.base, -24.0f, 24.0f);
    CONSTRAIN(p.time.cv, -1.6f, 1.6f);
    CONSTRAIN(p.size.cv, -1.6f, 1.6f);
    CONSTRAIN(p.shape.cv, -1.6f, 1.6f);
    CONSTRAIN(p.pitch.cv, -60.0f, 60.0f);
    p.monophonic_mode = false;

    ModulatedParameter d;
    d.base = Clamp01(value_[P_DENSITY]);
    d.cv = cv_patched_[CV_DENSITY] ? cv_[CV_DENSITY] : 0.0f;
    CONSTRAIN(d.cv, -1.0f, 1.0f);

    Processor::MixParameters m;
    m.feedback = Clamp01(value_[P_FEEDBACK]);
    m.dry_wet = Clamp01(value_[P_DRY_WET]);
    m.reverb_amount = Clamp01(value_[P_REVERB]);
    m.output_gate = gate_output_;

    if (trim_) {
      trim_ = false;
      if (!synth_mode_) {
        processor_.Trim();
      }
    }

    if (synth_mode_) {
      synth_.Render(
          seed_button_state, seed_input, freeze,
          Synth::Resolution(media_),
          d, p, m, output, size);
    } else {
      processor_.Process(
          seed_button_state, seed_input, freeze,
          d, p, m, input, output, size);
    }

    for (size_t i = 0; i < size; ++i) {
      FloatFrame o = output[i];
      CONSTRAIN(o.l, -1.0f, 1.0f);
      CONSTRAIN(o.r, -1.0f, 1.0f);
      if (fade_ < 1.0f) {
        o *= fade_;
        fade_ = std::min(fade_ + fade_increment_, 1.0f);
      }
      out_fifo_.Push(o);
    }
  }

  void FillParameter(
      RandomizedParameter* rp, Param base, Param amount, CvInput cv) {
    rp->base = value_[base];
    rp->attenuverter = value_[amount];
    CONSTRAIN(rp->attenuverter, -1.0f, 1.0f);
    rp->has_cv = cv_patched_[cv];
    rp->cv = cv_patched_[cv] ? cv_[cv] : 0.0f;
  }

  static inline float Clamp01(float x) {
    CONSTRAIN(x, 0.0f, 1.0f);
    return x;
  }

  Processor processor_;
  Synth synth_;

  uint8_t* delay_memory_;
  uint16_t* reverb_memory_;
  uint16_t* synth_reverb_memory_;

  float target_[P_LAST];
  float value_[P_LAST];
  float cv_[CV_LAST];
  bool cv_patched_[CV_LAST];

  bool freeze_;
  bool seed_button_;
  bool seed_locked_;
  int seed_tap_blocks_;
  bool seed_patched_;
  bool seed_gate_;
  int seed_trigger_samples_;
  GateFlags previous_seed_;

  Processor::Media media_;
  bool mono_;
  bool synth_mode_;
  bool gate_output_;
  float input_gain_;
  float soft_clipping_amount_;
  bool trim_;

  bool reconfigure_;
  float pd_sample_rate_;
  float internal_sample_rate_;
  int block_size_;
  float fade_;
  float fade_increment_;

  Interpolator in_interpolator_;
  Interpolator out_interpolator_;
  LowPass4 in_filter_;
  LowPass4 out_filter_;
  LowPass4 out_decimation_filter_;
  FrameFifo<256> in_fifo_;
  FrameFifo<256> out_fifo_;
};

}  // namespace

#ifndef BEADS_PD_NO_GLUE

// ----------------------------------------------------------------------------
// Pd glue
// ----------------------------------------------------------------------------

static t_class* beads_class;

typedef struct _beads {
  t_object x_obj;
  t_float x_f;
  Engine* engine;
  t_outlet* info_outlet;
} t_beads;

static t_int* beads_perform(t_int* w) {
  t_beads* x = (t_beads*)(w[1]);
  x->engine->Process(
      (t_sample*)(w[2]), (t_sample*)(w[3]),
      (t_sample*)(w[4]), (t_sample*)(w[5]),
      (int)(w[6]));
  return (w + 7);
}

static void beads_dsp(t_beads* x, t_signal** sp) {
  x->engine->set_pd_sample_rate(sp[0]->s_sr);
  dsp_add(beads_perform, 6, x,
      sp[0]->s_vec, sp[1]->s_vec, sp[2]->s_vec, sp[3]->s_vec,
      (t_int)sp[0]->s_n);
}

#define BEADS_PARAM_METHOD(name, param) \
  static void beads_##name(t_beads* x, t_floatarg f) { \
    x->engine->set_param(param, f); \
  }

BEADS_PARAM_METHOD(time, P_TIME)
BEADS_PARAM_METHOD(size, P_SIZE)
BEADS_PARAM_METHOD(shape, P_SHAPE)
BEADS_PARAM_METHOD(pitch, P_PITCH)
BEADS_PARAM_METHOD(time_amt, P_TIME_AMT)
BEADS_PARAM_METHOD(size_amt, P_SIZE_AMT)
BEADS_PARAM_METHOD(shape_amt, P_SHAPE_AMT)
BEADS_PARAM_METHOD(pitch_amt, P_PITCH_AMT)
BEADS_PARAM_METHOD(density, P_DENSITY)
BEADS_PARAM_METHOD(feedback, P_FEEDBACK)
BEADS_PARAM_METHOD(drywet, P_DRY_WET)
BEADS_PARAM_METHOD(reverb, P_REVERB)

#define BEADS_CV_METHOD(name, cv) \
  static void beads_##name(t_beads* x, t_floatarg f) { \
    x->engine->set_cv(cv, f); \
  }

BEADS_CV_METHOD(time_cv, CV_TIME)
BEADS_CV_METHOD(size_cv, CV_SIZE)
BEADS_CV_METHOD(shape_cv, CV_SHAPE)
BEADS_CV_METHOD(pitch_cv, CV_PITCH)
BEADS_CV_METHOD(density_cv, CV_DENSITY)

static void beads_unpatch(t_beads* x, t_symbol* s) {
  const char* n = s->s_name;
  bool all = !strcmp(n, "all");
  bool found = all;
  if (all || !strcmp(n, "time")) { x->engine->unpatch_cv(CV_TIME); found = true; }
  if (all || !strcmp(n, "size")) { x->engine->unpatch_cv(CV_SIZE); found = true; }
  if (all || !strcmp(n, "shape")) { x->engine->unpatch_cv(CV_SHAPE); found = true; }
  if (all || !strcmp(n, "pitch")) { x->engine->unpatch_cv(CV_PITCH); found = true; }
  if (all || !strcmp(n, "density")) { x->engine->unpatch_cv(CV_DENSITY); found = true; }
  if (all || !strcmp(n, "seed")) { x->engine->unpatch_seed(); found = true; }
  if (!found) {
    pd_error(x, "beads~: unpatch: unknown input '%s' "
        "(time, size, shape, pitch, density, seed, all)", n);
  }
}

static void beads_freeze(t_beads* x, t_floatarg f) {
  x->engine->set_freeze(f != 0);
}

static void beads_seed(t_beads* x, t_floatarg f) {
  x->engine->set_seed_button(f != 0);
}

static void beads_bang(t_beads* x) {
  x->engine->tap_seed_button();
}

static void beads_seedlock(t_beads* x, t_floatarg f) {
  x->engine->set_seed_locked(f != 0);
}

static void beads_gate(t_beads* x, t_floatarg f) {
  x->engine->set_seed_gate(f != 0);
}

static void beads_trig(t_beads* x) {
  x->engine->trigger_seed();
}

static void beads_quality(t_beads* x, t_floatarg f) {
  // 0 = digital (48 kHz, 16-bit) ... 3 = dirty tape (24 kHz, mu-law),
  // following the order of the quality LEDs. Internally, the media enum is
  // the reverse order.
  int q = (int)f;
  CONSTRAIN(q, 0, 3);
  x->engine->set_media(3 - q);
}

static void beads_mono(t_beads* x, t_floatarg f) {
  x->engine->set_mono(f != 0);
}

static void beads_synth(t_beads* x, t_floatarg f) {
  x->engine->set_synth_mode(f != 0);
}

static void beads_gatemode(t_beads* x, t_floatarg f) {
  x->engine->set_gate_output(f != 0);
}

static void beads_gain(t_beads* x, t_floatarg f) {
  x->engine->set_input_gain(f);
}

static void beads_trim(t_beads* x) {
  x->engine->Trim();
}

static void beads_clear(t_beads* x) {
  x->engine->Clear();
}

static void beads_reserve(t_beads* x) {
  outlet_float(x->info_outlet, x->engine->overwrite_reserve());
}

static void* beads_new(t_symbol* s, int argc, t_atom* argv) {
  (void)s;
  t_beads* x = (t_beads*)pd_new(beads_class);
  x->x_f = 0;
  x->engine = new Engine;
  x->engine->Init(sys_getsr());
  if (argc >= 1 && argv[0].a_type == A_FLOAT) {
    beads_quality(x, atom_getfloat(&argv[0]));
  }
  inlet_new(&x->x_obj, &x->x_obj.ob_pd, &s_signal, &s_signal);
  outlet_new(&x->x_obj, &s_signal);
  outlet_new(&x->x_obj, &s_signal);
  x->info_outlet = outlet_new(&x->x_obj, &s_float);
  return (void*)x;
}

static void beads_free(t_beads* x) {
  x->engine->Free();
  delete x->engine;
}

extern "C" {

#ifdef _WIN32
__declspec(dllexport)
#else
__attribute__((visibility("default")))
#endif
void beads_tilde_setup(void) {
  beads_class = class_new(
      gensym("beads~"),
      (t_newmethod)beads_new,
      (t_method)beads_free,
      sizeof(t_beads),
      CLASS_DEFAULT,
      A_GIMME, 0);
  CLASS_MAINSIGNALIN(beads_class, t_beads, x_f);
  class_addmethod(beads_class, (t_method)beads_dsp, gensym("dsp"), A_CANT, 0);

#define ADD_FLOAT(name) \
  class_addmethod(beads_class, (t_method)beads_##name, gensym(#name), \
      A_FLOAT, 0)

  ADD_FLOAT(time);
  ADD_FLOAT(size);
  ADD_FLOAT(shape);
  ADD_FLOAT(pitch);
  ADD_FLOAT(time_amt);
  ADD_FLOAT(size_amt);
  ADD_FLOAT(shape_amt);
  ADD_FLOAT(pitch_amt);
  ADD_FLOAT(density);
  ADD_FLOAT(feedback);
  ADD_FLOAT(drywet);
  ADD_FLOAT(reverb);
  ADD_FLOAT(time_cv);
  ADD_FLOAT(size_cv);
  ADD_FLOAT(shape_cv);
  ADD_FLOAT(pitch_cv);
  ADD_FLOAT(density_cv);
  ADD_FLOAT(freeze);
  ADD_FLOAT(seed);
  ADD_FLOAT(seedlock);
  ADD_FLOAT(gate);
  ADD_FLOAT(quality);
  ADD_FLOAT(mono);
  ADD_FLOAT(synth);
  ADD_FLOAT(gatemode);
  ADD_FLOAT(gain);
#undef ADD_FLOAT

  class_addbang(beads_class, (t_method)beads_bang);
  class_addmethod(beads_class, (t_method)beads_trig, gensym("trig"), A_NULL);
  class_addmethod(beads_class, (t_method)beads_trim, gensym("trim"), A_NULL);
  class_addmethod(beads_class, (t_method)beads_clear, gensym("clear"), A_NULL);
  class_addmethod(
      beads_class, (t_method)beads_reserve, gensym("reserve"), A_NULL);
  class_addmethod(
      beads_class, (t_method)beads_unpatch, gensym("unpatch"), A_SYMBOL, 0);
}

}  // extern "C"

#endif  // BEADS_PD_NO_GLUE
