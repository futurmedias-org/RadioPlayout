//! Le projet C# n'avait aucun test. Ceux-ci comparent le son a celui du vrai C# (`tests/golden`, ecrit par `tools/reference-client-audio`) et
//! remplacent Windows et les pilotes par des faux.

mod alloc_counter;
mod asio_tests;
mod backend_tests;
mod capture_tests;
mod decoder_tests;
mod fakes;
mod golden_tests;
mod wasapi_out_tests;
#[cfg(windows)]
mod windows_tests;
