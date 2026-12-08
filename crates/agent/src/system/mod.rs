mod apk;
mod apt;
mod apt_sources;
mod debversion;
mod dpkg;

use priscus_report::{Channel, Source, SourceKind};

use crate::root::Root;

pub trait SystemCollector {
    fn ecosystem(&self) -> &'static str;
    fn read_from(&self) -> &'static str;
    fn detect(&self, root: &Root) -> bool;
    fn collect(&self, root: &Root) -> Result<Source, String>;
}

fn collectors() -> Vec<Box<dyn SystemCollector>> {
    vec![Box::new(dpkg::Dpkg), Box::new(apk::Apk)]
}

/// A failing collector yields a broken source rather than an error for the whole run.
pub fn collect(root: &Root) -> Vec<Source> {
    let mut sources = Vec::new();
    for collector in collectors().iter().filter(|c| c.detect(root)) {
        let source = collector.collect(root).unwrap_or_else(|error| {
            log!(
                "warn",
                "system collector failed",
                ecosystem = collector.ecosystem(),
                error = &error
            );
            Source {
                kind: SourceKind::System,
                ecosystem: collector.ecosystem().to_owned(),
                location: "/".to_owned(),
                app: None,
                container: None,
                read_from: collector.read_from().to_owned(),
                channel: Channel::default(),
                packages: Vec::new(),
                error: Some(error),
            }
        });
        sources.push(source);
    }
    sources
}
