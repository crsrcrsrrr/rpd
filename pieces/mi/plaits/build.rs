fn main() {
    mi_build::compile(
        "plaits",
        &["plaits/dsp", "plaits/resources.cc", "stmlib/dsp/units.cc", "stmlib/dsp/atan.cc", "stmlib/utils/random.cc"],
        &[],
    );
}
