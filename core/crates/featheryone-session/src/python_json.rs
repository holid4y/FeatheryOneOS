//! Text as JSON, written the way Python's `json.dumps` does. The function lives in the shared
//! crate (`featheryone::python_json`) because the dual-boot code also has to write byte for byte
//! like the Python tooling; the session crate just forwards to it.

pub(crate) fn string(value: &str, ascii_only: bool) -> String {
    featheryone::python_json::string(value, ascii_only)
}
