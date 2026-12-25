//! Memes commandes, memes textes, memes codes de sortie, memes lignes en base que la version C#.

mod common;

use common::scenario::{check, check_on_maria};

macro_rules! scenarios {
    ($($name:ident),* $(,)?) => {
        $( #[test] fn $name() { check(stringify!($name)); } )*

        mod maria {
            $( #[test] fn $name() { super::check_on_maria(stringify!($name)); } )*
        }
    };
}

scenarios!(
    accounts,
    encoders,
    events,
    library,
    mairlist,
    playlist,
    program,
    programs,
    reports,
    stations,
    stereo_tool,
    voices
);
