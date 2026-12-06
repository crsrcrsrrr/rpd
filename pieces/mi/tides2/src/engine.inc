// [tides2~] -- Pure Data port of Mutable Instruments Tides (2018).
//
// The original DSP code (tides2/poly_slope_generator, tides2/ramp) is used
// unchanged. This file replaces the hardware layer: the ADC/pot reading of
// cv_reader.cc, the gate inputs and the main Process() function of tides.cc.
//
// The DSP runs directly at Pd's sample rate, in blocks of 8 samples like the
// hardware. All frequencies are normalized to Pd's sample rate, so pitch and
// timing are correct at any rate.
//
// Original code copyright 2017 Emilie Gillet, MIT license.

#include <algorithm>
#include <cmath>
#include <cstring>

#ifndef TIDES_PD_NO_GLUE
#include "m_pd.h"
#endif

#include "stmlib/dsp/dsp.h"
#include "stmlib/dsp/hysteresis_quantizer.h"
#include "stmlib/dsp/units.h"
#include "stmlib/utils/gate_flags.h"

#include "tides2/io_buffer.h"  // tides::Parameters
#include "tides2/poly_slope_generator.h"
#include "tides2/ramp/ramp_extractor.h"

using namespace tides;
using stmlib::GateFlags;

namespace {

const size_t kChunkSize = 8;  // Same as kBlockSize on the hardware.
const float kHardwareSampleRate = 62500.0f;
const float kVolt = 0.2f;  // Signal level of 1 V (1.0 = 5 V).
const float kGateThreshold = 1.0f * kVolt;
const float kMaxOutput = 8.125f;  // DAC limit, in volts.
const float kTriggerDuration = 0.005f;  // Seconds, for bang.

// Same tables as tides.cc.
const float kRootHz[3] = { 0.125f, 2.0f, 130.81f };

Ratio kRatios[20] = {
  { 0.0625f, 16 }, { 0.125f, 8 }, { 0.1666666f, 6 }, { 0.25f, 4 },
  { 0.3333333f, 3 }, { 0.5f, 2 }, { 0.6666666f, 3 }, { 0.75f, 4 },
  { 0.8f, 5 }, { 1.0f, 1 }, { 1.0f, 1 }, { 1.25f, 4 },
  { 1.3333333f, 3 }, { 1.5f, 2 }, { 2.0f, 1 }, { 3.0f, 1 },
  { 4.0f, 1 }, { 6.0f, 1 }, { 8.0f, 1 }, { 16.0f, 1 },
};

// Response curve of the SHAPE pot (cv_reader.cc).
float kShapeBreakpoints[] = {
  0.0f, 0.26f, 0.34f, 0.42f, 0.5f, 0.58f, 0.66f, 0.74f, 1.0f, 1.0f
};

enum Knob {
  K_FREQUENCY, K_SHAPE, K_SLOPE, K_SMOOTHNESS, K_SHIFT,
  K_FM_AMT, K_SHAPE_AMT, K_SLOPE_AMT, K_SMOOTHNESS_AMT, K_SHIFT_AMT,
  K_LAST
};

enum Jack { J_TRIG, J_CLOCK, J_FM, J_LAST };

// Signal inputs, one chunk at a time.
struct Inputs {
  const float* trig;
  const float* clock;
  const float* v_oct;
  const float* fm;
  const float* cv[4];  // shape, slope, smoothness, shift
};

class Engine {
 public:
  void Init(float sample_rate) {
    poly_slope_generator_.Init();
    ratio_index_quantizer_.Init(20, 0.05f, false);

    const float defaults[K_LAST] = {
      0.5f, 0.5f, 0.5f, 0.5f, 0.5f,
      0.0f, 0.0f, 0.0f, 0.0f, 0.0f
    };
    for (int i = 0; i < K_LAST; ++i) {
      knob_[i] = knob_lp_[i] = defaults[i];
    }
    note_cv_lp_ = fm_cv_lp_ = note_lp_ = 0.0f;
    std::fill(&cv_lp_[0], &cv_lp_[4], 0.0f);
    std::fill(&patched_[0], &patched_[J_LAST], false);
    previous_trig_ = previous_clock_ = stmlib::GATE_FLAG_LOW;
    trig_signal_high_ = clock_signal_high_ = false;
    gate_ = false;
    trigger_samples_ = 0;

    // Freshly baked settings of the module: looping, high range, gates.
    ramp_mode_ = RAMP_MODE_LOOPING;
    range_ = 2;
    output_mode_ = OUTPUT_MODE_GATES;
    previous_output_mode_ = output_mode_;
    must_reset_ramp_extractor_ = true;

    sample_rate_ = 0.0f;
    set_sample_rate(sample_rate);
  }

  void set_sample_rate(float sr) {
    if (sr <= 0.0f || sr == sample_rate_) {
      return;
    }
    sample_rate_ = sr;
    ramp_extractor_.Init(sr, 40.0f / sr);
    must_reset_ramp_extractor_ = true;

    // The hardware filters its controls once per block of 8 samples at
    // 62.5 kHz. Adjust the coefficients so the time constants stay the same.
    const float r = kHardwareSampleRate / sr;
    k_pot_ = Rescale(0.003f, r);
    k_note_cv_ = Rescale(0.2f, r);
    k_note_ = Rescale(0.2f, r);
    k_fm_cv_ = Rescale(0.3f, r);
    k_cv_ = Rescale(0.1f, r);
  }

  void set_knob(Knob k, float v) { knob_[k] = v; }
  void set_ramp_mode(int m) { CONSTRAIN(m, 0, 2); ramp_mode_ = RampMode(m); }
  void set_range(int r) { CONSTRAIN(r, 0, 2); range_ = r; }
  void set_output_mode(int m) {
    CONSTRAIN(m, 0, 3);
    output_mode_ = OutputMode(m);
  }
  void set_patched(Jack j, bool p) {
    patched_[j] = p;
    if (j == J_TRIG && !p) {
      gate_ = false;
      trigger_samples_ = 0;
    }
  }
  void set_gate(bool g) { gate_ = g; patched_[J_TRIG] = true; }
  void Trigger() {
    trigger_samples_ = int(kTriggerDuration * sample_rate_);
    patched_[J_TRIG] = true;
  }
  void Reset() {
    poly_slope_generator_.Init();
    ramp_extractor_.Reset();
    previous_trig_ = previous_clock_ = stmlib::GATE_FLAG_LOW;
  }

  // Renders up to kChunkSize samples. Outputs are written to out[0..3].
  void Process(const Inputs& in, float** out, size_t size) {
    GateFlags trig[kChunkSize];
    GateFlags clock[kChunkSize];
    for (size_t i = 0; i < size; ++i) {
      bool t = in.trig[i] > kGateThreshold;
      bool c = in.clock[i] > kGateThreshold;
      // A rising edge on a gate inlet counts as plugging in the jack.
      if (t && !trig_signal_high_) patched_[J_TRIG] = true;
      if (c && !clock_signal_high_) patched_[J_CLOCK] = true;
      trig_signal_high_ = t;
      clock_signal_high_ = c;

      t = t || gate_ || trigger_samples_ > 0;
      if (trigger_samples_ > 0) {
        --trigger_samples_;
      }
      previous_trig_ = trig[i] = stmlib::ExtractGateFlags(previous_trig_, t);
      previous_clock_ = clock[i] = stmlib::ExtractGateFlags(previous_clock_, c);
    }
    if (in.fm[0] != 0.0f) {
      patched_[J_FM] = true;
    }

    ReadControls(in);

    const Range range = range_ < 2 ? RANGE_CONTROL : RANGE_AUDIO;
    float transposition = parameters_.frequency + parameters_.fm;
    CONSTRAIN(transposition, -128.0f, 127.0f);

    float frequency;
    if (patched_[J_CLOCK]) {
      if (must_reset_ramp_extractor_) {
        ramp_extractor_.Reset();
      }
      Ratio r = ratio_index_quantizer_.Lookup(
          kRatios, 0.5f + transposition * 0.0105f);
      frequency = ramp_extractor_.Process(
          range == RANGE_AUDIO,
          range == RANGE_AUDIO && ramp_mode_ == RAMP_MODE_AR,
          r, clock, ramp_, size);
      must_reset_ramp_extractor_ = false;
    } else {
      frequency = kRootHz[range_] / sample_rate_ * \
          stmlib::SemitonesToRatio(transposition);
      must_reset_ramp_extractor_ = true;
    }

    if (output_mode_ != previous_output_mode_) {
      poly_slope_generator_.Reset();
      previous_output_mode_ = output_mode_;
    }

    static GateFlags no_gate[kChunkSize] = { 0 };
    PolySlopeGenerator::OutputSample samples[kChunkSize];
    poly_slope_generator_.Render(
        ramp_mode_, output_mode_, range, frequency,
        parameters_.slope, parameters_.shape,
        parameters_.smoothness, parameters_.shift,
        patched_[J_TRIG] ? trig : no_gate,
        !patched_[J_TRIG] && patched_[J_CLOCK] ? ramp_ : NULL,
        samples, size);

    for (size_t i = 0; i < size; ++i) {
      for (int j = 0; j < 4; ++j) {
        float v = samples[i].channel[j];
        CONSTRAIN(v, -kMaxOutput, kMaxOutput);
        out[j][i] = v * kVolt;
      }
    }
  }

 private:
  // Equivalent of CvReader::Read(), with knob values coming from messages and
  // CVs from signal inlets.
  void ReadControls(const Inputs& in) {
    for (int i = 0; i < K_LAST; ++i) {
      ONE_POLE(knob_lp_[i], knob_[i], k_pot_);
    }

    // Note: FREQUENCY knob spans 8 octaves, V/OCT input is in volts.
    ONE_POLE(note_cv_lp_, in.v_oct[0] * 12.0f, k_note_cv_);
    float note = Clamp01(knob_lp_[K_FREQUENCY]) * 96.0f - 48.0f + note_cv_lp_;
    CONSTRAIN(note, -96.0f, 96.0f);
    ONE_POLE(note_lp_, note, k_note_);
    parameters_.frequency = note_lp_;

    // FM: 96 semitones per 5 V at full attenuverter, as on the hardware.
    // With nothing patched, the attenuverter is a +/-1 semitone fine tune.
    ONE_POLE(fm_cv_lp_, in.fm[0], k_fm_cv_);
    const float fm_amt = Clamp(knob_lp_[K_FM_AMT], -1.0f, 1.0f);
    if (patched_[J_FM]) {
      parameters_.fm = fm_cv_lp_ * kVolt * 96.0f * fm_amt;
      CONSTRAIN(parameters_.fm, -96.0f, 96.0f);
    } else {
      parameters_.fm = fm_amt;
    }

    float* p[4] = {
      &parameters_.shape, &parameters_.slope,
      &parameters_.smoothness, &parameters_.shift
    };
    for (int i = 0; i < 4; ++i) {
      ONE_POLE(cv_lp_[i], in.cv[i][0], k_cv_);
      float pot = Clamp01(knob_lp_[K_SHAPE + i]);
      if (i == 0) {
        pot = stmlib::Interpolate(kShapeBreakpoints, pot, 8.0f);
      }
      const float amt = Clamp(knob_lp_[K_SHAPE_AMT + i], -1.0f, 1.0f);
      *p[i] = Clamp01(pot + cv_lp_[i] * amt);
    }
  }

  static float Rescale(float coefficient, float ratio) {
    return 1.0f - powf(1.0f - coefficient, ratio);
  }
  static float Clamp(float x, float lo, float hi) {
    CONSTRAIN(x, lo, hi);
    return x;
  }
  static float Clamp01(float x) { return Clamp(x, 0.0f, 1.0f); }

  PolySlopeGenerator poly_slope_generator_;
  RampExtractor ramp_extractor_;
  stmlib::HysteresisQuantizer2 ratio_index_quantizer_;
  Parameters parameters_;
  float ramp_[kChunkSize];

  float knob_[K_LAST];
  float knob_lp_[K_LAST];
  float note_cv_lp_;
  float note_lp_;
  float fm_cv_lp_;
  float cv_lp_[4];
  float k_pot_, k_note_cv_, k_note_, k_fm_cv_, k_cv_;

  bool patched_[J_LAST];
  GateFlags previous_trig_;
  GateFlags previous_clock_;
  bool trig_signal_high_;
  bool clock_signal_high_;
  bool gate_;
  int trigger_samples_;

  RampMode ramp_mode_;
  int range_;
  OutputMode output_mode_;
  OutputMode previous_output_mode_;
  bool must_reset_ramp_extractor_;
  float sample_rate_;
};

}  // namespace

#ifndef TIDES_PD_NO_GLUE

// ----------------------------------------------------------------------------
// Pd glue
// ----------------------------------------------------------------------------

static t_class* tides2_class;

static const int kNumSignalInlets = 8;
static const int kNumSignalOutlets = 4;
static const int kNumSignals = kNumSignalInlets + kNumSignalOutlets;

typedef struct _tides2 {
  t_object x_obj;
  t_float x_f;
  Engine* engine;
  t_sample* io[kNumSignals];
} t_tides2;

static t_int* tides2_perform(t_int* w) {
  t_tides2* x = (t_tides2*)(w[1]);
  t_sample** io = x->io;
  const int n = (int)(w[2]);

  // Inputs and outputs may share buffers: each chunk is read in full before
  // its outputs are written.
  for (int offset = 0; offset < n; offset += kChunkSize) {
    const size_t size = std::min(size_t(n - offset), kChunkSize);
    float in_copy[kNumSignalInlets][kChunkSize];
    for (int i = 0; i < kNumSignalInlets; ++i) {
      std::copy(io[i] + offset, io[i] + offset + size, in_copy[i]);
    }
    Inputs in;
    in.trig = in_copy[0];
    in.clock = in_copy[1];
    in.v_oct = in_copy[2];
    in.fm = in_copy[3];
    for (int i = 0; i < 4; ++i) {
      in.cv[i] = in_copy[4 + i];
    }
    float* out[kNumSignalOutlets];
    for (int i = 0; i < kNumSignalOutlets; ++i) {
      out[i] = io[kNumSignalInlets + i] + offset;
    }
    x->engine->Process(in, out, size);
  }
  return (w + 3);
}

static void tides2_dsp(t_tides2* x, t_signal** sp) {
  x->engine->set_sample_rate(sp[0]->s_sr);
  for (int i = 0; i < kNumSignals; ++i) {
    x->io[i] = sp[i]->s_vec;
  }
  dsp_add(tides2_perform, 2, x, (t_int)sp[0]->s_n);
}

#define TIDES2_KNOB_METHOD(name, knob) \
  static void tides2_##name(t_tides2* x, t_floatarg f) { \
    x->engine->set_knob(knob, f); \
  }

TIDES2_KNOB_METHOD(frequency, K_FREQUENCY)
TIDES2_KNOB_METHOD(shape, K_SHAPE)
TIDES2_KNOB_METHOD(slope, K_SLOPE)
TIDES2_KNOB_METHOD(smoothness, K_SMOOTHNESS)
TIDES2_KNOB_METHOD(shift, K_SHIFT)
TIDES2_KNOB_METHOD(fm_amt, K_FM_AMT)
TIDES2_KNOB_METHOD(shape_amt, K_SHAPE_AMT)
TIDES2_KNOB_METHOD(slope_amt, K_SLOPE_AMT)
TIDES2_KNOB_METHOD(smoothness_amt, K_SMOOTHNESS_AMT)
TIDES2_KNOB_METHOD(shift_amt, K_SHIFT_AMT)

static void tides2_mode(t_tides2* x, t_floatarg f) {
  x->engine->set_ramp_mode((int)f);
}

static void tides2_range(t_tides2* x, t_floatarg f) {
  x->engine->set_range((int)f);
}

static void tides2_output(t_tides2* x, t_floatarg f) {
  x->engine->set_output_mode((int)f);
}

static void tides2_bang(t_tides2* x) {
  x->engine->Trigger();
}

static void tides2_gate(t_tides2* x, t_floatarg f) {
  x->engine->set_gate(f != 0);
}

static void tides2_reset(t_tides2* x) {
  x->engine->Reset();
}

static void tides2_set_patch(t_tides2* x, t_symbol* s, bool patched) {
  const char* n = s->s_name;
  bool all = !strcmp(n, "all");
  bool found = all;
  if (all || !strcmp(n, "trig")) {
    x->engine->set_patched(J_TRIG, patched);
    found = true;
  }
  if (all || !strcmp(n, "clock")) {
    x->engine->set_patched(J_CLOCK, patched);
    found = true;
  }
  if (all || !strcmp(n, "fm")) {
    x->engine->set_patched(J_FM, patched);
    found = true;
  }
  if (!found) {
    pd_error(x, "tides2~: unknown input '%s' (trig, clock, fm, all)", n);
  }
}

static void tides2_patch(t_tides2* x, t_symbol* s) {
  tides2_set_patch(x, s, true);
}

static void tides2_unpatch(t_tides2* x, t_symbol* s) {
  tides2_set_patch(x, s, false);
}

static void* tides2_new(t_symbol* s, int argc, t_atom* argv) {
  (void)s;
  t_tides2* x = (t_tides2*)pd_new(tides2_class);
  x->x_f = 0;
  x->engine = new Engine;
  x->engine->Init(sys_getsr());
  // Creation arguments: mode range output.
  if (argc >= 1) x->engine->set_ramp_mode((int)atom_getfloat(&argv[0]));
  if (argc >= 2) x->engine->set_range((int)atom_getfloat(&argv[1]));
  if (argc >= 3) x->engine->set_output_mode((int)atom_getfloat(&argv[2]));
  for (int i = 1; i < kNumSignalInlets; ++i) {
    inlet_new(&x->x_obj, &x->x_obj.ob_pd, &s_signal, &s_signal);
  }
  for (int i = 0; i < kNumSignalOutlets; ++i) {
    outlet_new(&x->x_obj, &s_signal);
  }
  return (void*)x;
}

static void tides2_free(t_tides2* x) {
  delete x->engine;
}

extern "C" {

#ifdef _WIN32
__declspec(dllexport)
#else
__attribute__((visibility("default")))
#endif
void tides2_tilde_setup(void) {
  tides2_class = class_new(
      gensym("tides2~"),
      (t_newmethod)tides2_new,
      (t_method)tides2_free,
      sizeof(t_tides2),
      CLASS_DEFAULT,
      A_GIMME, 0);
  CLASS_MAINSIGNALIN(tides2_class, t_tides2, x_f);
  class_addmethod(
      tides2_class, (t_method)tides2_dsp, gensym("dsp"), A_CANT, 0);

#define ADD_FLOAT(name) \
  class_addmethod(tides2_class, (t_method)tides2_##name, gensym(#name), \
      A_FLOAT, 0)

  ADD_FLOAT(frequency);
  ADD_FLOAT(shape);
  ADD_FLOAT(slope);
  ADD_FLOAT(smoothness);
  ADD_FLOAT(shift);
  ADD_FLOAT(fm_amt);
  ADD_FLOAT(shape_amt);
  ADD_FLOAT(slope_amt);
  ADD_FLOAT(smoothness_amt);
  ADD_FLOAT(shift_amt);
  ADD_FLOAT(mode);
  ADD_FLOAT(range);
  ADD_FLOAT(output);
  ADD_FLOAT(gate);
#undef ADD_FLOAT

  class_addbang(tides2_class, (t_method)tides2_bang);
  class_addmethod(
      tides2_class, (t_method)tides2_reset, gensym("reset"), A_NULL);
  class_addmethod(
      tides2_class, (t_method)tides2_patch, gensym("patch"), A_SYMBOL, 0);
  class_addmethod(
      tides2_class, (t_method)tides2_unpatch, gensym("unpatch"), A_SYMBOL, 0);
}

}  // extern "C"

#endif  // TIDES_PD_NO_GLUE
