//! Mini serveurs de streaming : tester un encodeur sans Icecast ni SHOUTcast.

mod mini_stream_servers;

pub use mini_stream_servers::{MiniIcecastServer, MiniShoutcastServer, ReceivedRequest};
