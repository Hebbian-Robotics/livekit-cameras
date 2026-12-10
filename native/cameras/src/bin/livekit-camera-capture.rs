fn main() -> Result<(), cameras::capture_process::CaptureProcessError> {
    cameras::capture_process::run(std::env::args_os())
}
