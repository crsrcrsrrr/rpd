fn main() {
    mi_build::compile(
        "elements",
        &["elements/dsp", "elements/resources.cc", "stmlib/dsp/units.cc", "stmlib/dsp/atan.cc", "stmlib/utils/random.cc"],
        &[],
    );
}
