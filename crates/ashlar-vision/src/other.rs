pub fn go_slowly() {}

pub fn version() -> u32 {
    0
}

pub fn print(_: &[u8]) -> Result<Vec<f32>, String> {
    Err("This system cannot look at pictures".into())
}

pub fn words(_: &[u8]) -> Result<String, String> {
    Err("This system cannot read pictures".into())
}
