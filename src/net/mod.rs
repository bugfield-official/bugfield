//! Network services: the game gate (TCP), the dispatch (HTTP), the launcher's account service
//! (HTTPS), and the client-log and pay ports (logged only). Each limits its connections and
//! keeps accepting whatever happens (limits).

pub mod gate;
pub mod http;
pub mod https;
pub mod limits;
pub mod request;
pub mod sink;
