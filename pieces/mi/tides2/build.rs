fn main() {
    mi_build::compile(
        "tides2",
        &["tides2/poly_slope_generator.cc", "tides2/ramp/ramp_extractor.cc", "tides2/resources.cc", "stmlib/dsp/units.cc"],
        &[],
    );
    println!("cargo:rerun-if-changed=src/engine.inc");
}
