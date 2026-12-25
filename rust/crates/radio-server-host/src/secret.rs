//! Secret lu sur l'entree standard, jamais en argument (historique du shell, `ps`).

use std::io::{self, IsTerminal};

/// Redirigee (`echo … | radio-server …`) : une ligne. Au clavier : sans echo, une etoile par caractere.
pub fn read(prompt: &str) -> io::Result<String> {
    let input = io::stdin();
    #[cfg(unix)]
    if input.is_terminal() {
        return keyboard::read(prompt);
    }
    if input.is_terminal() {
        crate::output::write(prompt);
    }
    let mut line = String::new();
    input.read_line(&mut line)?;
    Ok(line.trim().to_owned())
}

#[cfg(unix)]
mod keyboard {
    use std::io::{self, Read, Stdin};

    use rustix::termios::{LocalModes, OptionalActions, SpecialCodeIndex, Termios, tcgetattr, tcsetattr};

    const BACKSPACE: [u8; 2] = [0x08, 0x7f];

    /// Rend le terminal comme il etait, quoi qu'il arrive.
    struct Hidden(Stdin, Termios);

    impl Hidden {
        fn new() -> io::Result<Self> {
            let input = io::stdin();
            let before = tcgetattr(&input)?;
            let mut hidden = before.clone();
            // Ctrl+C reste un signal, mais il laisserait le terminal muet : lu comme une touche, il annule.
            hidden.local_modes.remove(LocalModes::ECHO | LocalModes::ICANON | LocalModes::ISIG);
            hidden.special_codes[SpecialCodeIndex::VMIN] = 1;
            hidden.special_codes[SpecialCodeIndex::VTIME] = 0;
            tcsetattr(&input, OptionalActions::Now, &hidden)?;
            Ok(Hidden(input, before))
        }
    }

    impl Drop for Hidden {
        fn drop(&mut self) {
            _ = tcsetattr(&self.0, OptionalActions::Now, &self.1);
        }
    }

    pub fn read(prompt: &str) -> io::Result<String> {
        let hidden = Hidden::new()?;
        crate::output::write(prompt);
        let mut typed: Vec<u8> = Vec::new();
        for byte in hidden.0.lock().bytes() {
            match byte? {
                b'\r' | b'\n' => break,
                0x03 => return Err(io::Error::new(io::ErrorKind::Interrupted, "saisie annulee")),
                byte if BACKSPACE.contains(&byte) => erase(&mut typed),
                byte if byte.is_ascii_control() => {}
                byte => {
                    typed.push(byte);
                    // Une etoile par caractere, pas par octet.
                    if !is_continuation(byte) {
                        crate::output::write("*");
                    }
                }
            }
        }
        crate::output::write("\n");
        Ok(String::from_utf8_lossy(&typed).trim().to_owned())
    }

    fn erase(typed: &mut Vec<u8>) {
        while let Some(byte) = typed.pop() {
            if !is_continuation(byte) {
                crate::output::write("\u{8} \u{8}");
                break;
            }
        }
    }

    fn is_continuation(byte: u8) -> bool {
        byte & 0xc0 == 0x80
    }
}
