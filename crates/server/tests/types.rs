//! `web/src/lib/api/types.gen.ts` holds the TypeScript twins of the API types.
//! Regenerate it with `UPDATE_API_TYPES=1 cargo test -p priscus-server --test types`.

use std::collections::BTreeMap;
use std::path::Path;

use priscus_server::api::{
    admin::{AdminUser, Invitation, NewUser, OrphanHost, Removal, ResetLink, UserChanges},
    alert_rules::{AlertRuleDetail, AlertRuleSettings},
    auth::LoginRequest,
    ecosystems::Ecosystem,
    host_packages::HostPackages,
    hosts::{Enrolled, Filters, Host, HostChanges, NewHost, NewOwners, RotatedToken},
    links::{InviteDetails, NewPassword},
    me::{ProfileChanges, User},
    overview::Overview,
    packages::{PackageDetail, PackagePage, Paging},
    reports::Accepted,
    rules::{NewRule, RuleChanges, RuleDetail},
    status::Status,
    tokens::{ApiToken, CreatedApiToken, NewApiToken},
    users::{UserSearch, UserSummary},
};
use ts_rs::{Config, TS, TypeVisitor};

const OUTPUT: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../web/src/lib/api/types.gen.ts"
);

/// Declarations by type name, collected from a type and everything it refers to.
struct Declarations<'a> {
    config: &'a Config,
    by_name: BTreeMap<String, String>,
}

impl Declarations<'_> {
    fn add<T: TS + 'static + ?Sized>(&mut self) {
        if T::output_path().is_none() {
            return;
        }
        let name = T::ident(self.config);
        let declaration = T::decl(self.config);
        match self.by_name.insert(name.clone(), declaration.clone()) {
            Some(earlier) => assert_eq!(earlier, declaration, "two API types are named {name}"),
            None => T::visit_dependencies(self),
        }
    }
}

impl TypeVisitor for Declarations<'_> {
    fn visit<T: TS + 'static + ?Sized>(&mut self) {
        self.add::<T>();
    }
}

fn generate() -> String {
    // Timestamps are strings and ids fit a double, so large integers become plain numbers.
    let config = Config::new().with_large_int("number");
    let mut declarations = Declarations {
        config: &config,
        by_name: BTreeMap::new(),
    };
    declarations.add::<Accepted>();
    declarations.add::<AdminUser>();
    declarations.add::<AlertRuleDetail>();
    declarations.add::<AlertRuleSettings>();
    declarations.add::<ApiToken>();
    declarations.add::<CreatedApiToken>();
    declarations.add::<Invitation>();
    declarations.add::<InviteDetails>();
    declarations.add::<NewApiToken>();
    declarations.add::<NewPassword>();
    declarations.add::<NewUser>();
    declarations.add::<OrphanHost>();
    declarations.add::<ProfileChanges>();
    declarations.add::<Removal>();
    declarations.add::<ResetLink>();
    declarations.add::<RotatedToken>();
    declarations.add::<UserChanges>();
    declarations.add::<Ecosystem>();
    declarations.add::<Enrolled>();
    declarations.add::<Filters>();
    declarations.add::<Host>();
    declarations.add::<HostChanges>();
    declarations.add::<HostPackages>();
    declarations.add::<LoginRequest>();
    declarations.add::<NewHost>();
    declarations.add::<NewOwners>();
    declarations.add::<Overview>();
    declarations.add::<PackageDetail>();
    declarations.add::<PackagePage>();
    declarations.add::<Paging>();
    declarations.add::<NewRule>();
    declarations.add::<RuleChanges>();
    declarations.add::<RuleDetail>();
    declarations.add::<Status>();
    declarations.add::<User>();
    declarations.add::<UserSearch>();
    declarations.add::<UserSummary>();

    let mut out = String::from("// Written by tests/types.rs. Do not edit by hand.\n\n");
    for declaration in declarations.by_name.values() {
        out.push_str("export ");
        out.push_str(declaration);
        out.push_str("\n\n");
    }
    out.truncate(out.trim_end().len());
    out.push('\n');
    out
}

#[test]
fn committed_types_match_the_api() {
    let generated = generate();
    if std::env::var_os("UPDATE_API_TYPES").is_some() {
        std::fs::write(OUTPUT, &generated).expect("writing types.gen.ts");
    }
    let committed = std::fs::read_to_string(Path::new(OUTPUT)).unwrap_or_default();
    assert!(
        committed == generated,
        "web/src/lib/api/types.gen.ts is out of date; run UPDATE_API_TYPES=1 cargo test -p priscus-server --test types"
    );
}
