// Streaming stereo resampler used to run the Beads DSP at its native internal
// sample rate (24, 32 or 48 kHz depending on the quality setting) whatever
// Pd's sample rate is.
//
// Interpolation is 4-point Hermite. A 4th-order Butterworth low-pass is
// applied on the high-rate side to limit aliasing and imaging.

#ifndef BEADS_PD_RESAMPLER_H_
#define BEADS_PD_RESAMPLER_H_

#include <cmath>

#include "beads/dsp/frame.h"

namespace beads_pd {

using beads::FloatFrame;

class Biquad {
 public:
  void Init() { Reset(); b0_ = 1.0f; b1_ = b2_ = a1_ = a2_ = 0.0f; }
  void Reset() { x1_[0] = x1_[1] = x2_[0] = x2_[1] = 0.0f;
                 y1_[0] = y1_[1] = y2_[0] = y2_[1] = 0.0f; }

  // RBJ low-pass. f is the cutoff relative to the sample rate.
  void SetLowPass(float f, float q) {
    const double w = 2.0 * M_PI * f;
    const double alpha = sin(w) / (2.0 * q);
    const double c = cos(w);
    const double a0 = 1.0 + alpha;
    b0_ = float((1.0 - c) / 2.0 / a0);
    b1_ = float((1.0 - c) / a0);
    b2_ = b0_;
    a1_ = float(-2.0 * c / a0);
    a2_ = float((1.0 - alpha) / a0);
  }

  inline float Process(float x, int ch) {
    float y = b0_ * x + b1_ * x1_[ch] + b2_ * x2_[ch]
        - a1_ * y1_[ch] - a2_ * y2_[ch];
    x2_[ch] = x1_[ch]; x1_[ch] = x;
    y2_[ch] = y1_[ch]; y1_[ch] = y;
    return y;
  }

 private:
  float b0_, b1_, b2_, a1_, a2_;
  float x1_[2], x2_[2], y1_[2], y2_[2];
};

class LowPass4 {
 public:
  void Init(float cutoff) {
    enabled_ = cutoff < 0.49f;
    s_[0].Init();
    s_[1].Init();
    if (enabled_) {
      s_[0].SetLowPass(cutoff, 0.54119610f);
      s_[1].SetLowPass(cutoff, 1.30656296f);
    }
  }
  inline FloatFrame Process(FloatFrame f) {
    if (!enabled_) return f;
    f.l = s_[1].Process(s_[0].Process(f.l, 0), 0);
    f.r = s_[1].Process(s_[0].Process(f.r, 1), 1);
    return f;
  }
 private:
  bool enabled_;
  Biquad s_[2];
};

inline float Hermite(float xm1, float x0, float x1, float x2, float t) {
  const float c = (x1 - xm1) * 0.5f;
  const float v = x0 - x1;
  const float w = c + v;
  const float a = w + v + (x2 - x0) * 0.5f;
  const float b_neg = w + a;
  return ((((a * t) - b_neg) * t + c) * t + x0);
}

// Interpolating reader. `step` is the number of input samples consumed per
// output sample.
class Interpolator {
 public:
  void Init(double step) {
    step_ = step;
    phase_ = 0.0;
    for (int i = 0; i < 4; ++i) h_[i] = 0.0f;
  }

  inline void Push(FloatFrame f) {
    h_[0] = h_[1]; h_[1] = h_[2]; h_[2] = h_[3]; h_[3] = f;
  }

  // Interpolates between h_[1] and h_[2].
  inline FloatFrame Read() const {
    const float t = float(phase_);
    FloatFrame o;
    o.l = Hermite(h_[0].l, h_[1].l, h_[2].l, h_[3].l, t);
    o.r = Hermite(h_[0].r, h_[1].r, h_[2].r, h_[3].r, t);
    return o;
  }

  double step_;
  double phase_;
  FloatFrame h_[4];
};

// Fixed-capacity FIFO of frames.
template<int capacity>
class FrameFifo {
 public:
  void Init() { read_ = write_ = 0; }
  inline int size() const { return write_ - read_; }
  inline void Push(FloatFrame f) {
    if (write_ == capacity) Compact();
    if (write_ < capacity) data_[write_++] = f;
  }
  inline FloatFrame Pop() { return data_[read_++]; }
  inline FloatFrame* read_ptr() { return &data_[read_]; }
  inline void Skip(int n) { read_ += n; }
  void Compact() {
    int n = size();
    for (int i = 0; i < n; ++i) data_[i] = data_[read_ + i];
    read_ = 0;
    write_ = n;
  }
 private:
  FloatFrame data_[capacity];
  int read_;
  int write_;
};

}  // namespace beads_pd

#endif  // BEADS_PD_RESAMPLER_H_
