// A macro because the keys are written as bare identifiers and the output format stays in one place.
macro_rules! log {
    ($level:literal, $msg:expr $(, $key:ident = $value:expr)* $(,)?) => {
        eprintln!(
            concat!("level=", $level, " msg={:?}", $(" ", stringify!($key), "={:?}"),*),
            $msg, $($value),*
        )
    };
}
