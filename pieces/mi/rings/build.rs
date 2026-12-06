fn main() {
    mi_build::compile(
        "rings",
        &["rings/dsp", "rings/resources.cc", "stmlib/dsp/units.cc", "stmlib/dsp/atan.cc", "stmlib/utils/random.cc"],
        &[],
    );
}
