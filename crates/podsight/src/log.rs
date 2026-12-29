use tracing_subscriber::EnvFilter;

/// kube-rs warns about an answer that it can't read by writing all of it, and
/// that can contain passwords. The error itself reaches us as well.
const WHOLE_ANSWERS: &str = "kube_client::client=error";

/// What goes to the terminal. `wanted` is what the user put in `RUST_LOG`.
pub fn log_filter(wanted: Option<&str>) -> EnvFilter {
    let wanted = wanted.and_then(|wanted| EnvFilter::try_new(wanted).ok());
    let filter = wanted.unwrap_or_else(|| EnvFilter::new("warn"));
    match WHOLE_ANSWERS.parse() {
        Ok(directive) => filter.add_directive(directive),
        Err(_) => EnvFilter::new("off"),
    }
}
