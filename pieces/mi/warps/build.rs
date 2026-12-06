fn main() {
    mi_build::compile(
        "warps",
        &["warps/dsp", "warps/resources.cc", "stmlib/dsp/units.cc", "stmlib/dsp/atan.cc", "stmlib/utils/random.cc"],
        &[],
    );
}
