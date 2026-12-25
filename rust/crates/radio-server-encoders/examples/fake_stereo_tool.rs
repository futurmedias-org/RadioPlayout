//! Faux stereo_tool_cmd des tests : voir `radio_server_encoders::testing::fake_stereo_tool`.

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    std::process::exit(radio_server_encoders::testing::fake_stereo_tool::run(&args));
}
