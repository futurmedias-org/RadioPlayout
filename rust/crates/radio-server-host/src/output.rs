//! Ecrire sur la sortie standard sans tomber quand le lecteur est parti (`radio-server … | head`).

macro_rules! say {
    () => { $crate::output::line("") };
    ($($arg:tt)*) => { $crate::output::line(&format!($($arg)*)) };
}

pub fn line(text: &str) {
    write(&format!("{text}\n"));
}

pub fn write(text: &str) {
    use std::io::Write;
    let mut out = std::io::stdout().lock();
    _ = out.write_all(text.as_bytes()).and_then(|()| out.flush());
}
