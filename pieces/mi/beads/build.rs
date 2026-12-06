fn main() {
    // synth.cc is built inside the shim (its TEST-only printf silenced)
    mi_build::compile(
        "beads",
        &["beads/dsp", "beads/resources.cc", "stmlib/utils/random.cc", "stmlib/dsp/units.cc"],
        &["beads/dsp/synth.cc"],
    );
    println!("cargo:rerun-if-changed=src/engine.inc");
    println!("cargo:rerun-if-changed=src/resampler.h");
}
