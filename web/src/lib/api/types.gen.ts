// Written by tests/types.rs. Do not edit by hand.

export type Accepted = { host: string, };

export type Access = "owned" | "public";

export type AdminUser = { id: number, email: string, name: string, is_admin: boolean, disabled: boolean, 
/**
 * The user has not yet set a password from their invite.
 */
invite_pending: boolean, created_at: string, };

export type AlertRuleDetail = { id: number, settings: AlertRuleSettings, 
/**
 * When the next digest goes out; `None` for immediate rules and until it is scheduled.
 */
next_send_at: string | null, created_at: string, };

export type AlertRuleSettings = { name: string, hosts: HostChoice, 
/**
 * Empty means every ecosystem.
 */
ecosystems: Array<string>, 
/**
 * `ecosystem:name`. Empty means every package.
 */
packages: Array<string>, min_drift: MinDrift, include_stale: boolean, timing: Timing, layout: Layout, 
/**
 * RFC 3339. While it is in the future the rule records matches but sends nothing.
 */
muted_until: string | null, };

export type ApiToken = { id: number, name: string | null, created_at: string, last_used_at: string | null, };

export type AppliedRule = { id: number, effect: Effect, reason: string | null, };

export type Change = { at: string, host_id: number, host_name: string, source: string, ecosystem: string, package: string | null, 
/**
 * `added`, `removed`, `upgraded`, `downgraded`, `source_added` or `source_removed`.
 */
kind: string, from_version: string | null, to_version: string | null, };

export type CollectorError = { scope: string, message: string, };

export type Counts = { current: number, patch: number, minor: number, major: number, unknown: number, };

export type CreatedApiToken = { id: number, name: string, 
/**
 * Shown once; only its hash is stored.
 */
token: string, };

export type Drift = "current" | "patch" | "minor" | "major" | "unknown";

export type Ecosystem = { id: string, label: string, };

export type Effect = { "kind": "ignore", classes?: Array<Drift> | null, } | { "kind": "pin", range: VersionRange, } | { "kind": "snooze", until: string | null, until_latest?: string | null, };

export type Enrolled = { host: Host, 
/**
 * Shown once; only its hash is stored.
 */
token: string, install_command: string, };

export type Filters = { environment?: string, access?: Relation, ecosystem?: string, drift?: Drift, 
/**
 * Case-insensitive substring of the host name, or of the package name on `/packages`.
 */
q?: string, };

export type Host = { id: number, name: string, hostname: string | null, 
/**
 * Unset until the first report names one.
 */
environment: string | null, access: Access, relation: Relation, owners: Array<Owner>, created_at: string, last_report_at: string | null, stale: boolean, reboot_required: boolean | null, agent_version: string | null, arch: string | null, os_name: string | null, os_version: string | null, kernel_running: string | null, kernel_latest: string | null, 
/**
 * When the host's apt package lists were last refreshed; unset for hosts without apt.
 */
apt_lists_updated_at: string | null, counts: Counts, errors: Array<CollectorError>, };

export type HostChanges = { name?: string, access?: Access, };

export type HostChoice = { "kind": "visible" } | { "kind": "mine" } | { "kind": "chosen", hosts: Array<number>, environments: Array<string>, };

export type HostPackages = { host: Host, sources: Array<HostSource>, };

export type HostSource = { id: number, kind: string, ecosystem: string, container: string | null, app: string | null, location: string, error: string | null, counts: Counts, packages: Array<InstalledPackage>, };

export type InstalledPackage = { installed_id: number, name: string, version: string, latest: string | null, latest_in_major: string | null, drift: Drift, releases_behind: number | null, behind_since: string | null, direct: boolean | null, rule: AppliedRule | null, counted: boolean, upstream: UpstreamState | null, };

export type Invitation = { user: AdminUser, 
/**
 * Shown once; email delivery comes with the mail work package.
 */
link: string, };

export type InviteDetails = { email: string, name: string, };

export type Layout = "host" | "package";

export type LoginRequest = { email: string, password: string, };

export type MinDrift = "patch" | "minor" | "major";

export type NewApiToken = { name: string, };

export type NewHost = { name: string, 
/**
 * Defaults to the caller alone; must include the caller.
 */
owners?: Array<number>, access: Access, 
/**
 * Only fills in the install command: the agent's own config names the environment.
 */
environment?: string, };

export type NewOwners = { owners: Array<number>, };

export type NewPassword = { token: string, password: string, };

export type NewRule = { ecosystem: string, package: string, scope: NewScope, effect: Effect, reason: string | null, };

export type NewScope = { "kind": "owned" } | { "kind": "environment", name: string, } | { "kind": "host", host_id: number, } | { "kind": "source", source_id: number, };

export type NewUser = { email: string, name: string, is_admin: boolean, };

export type OrphanHost = { id: number, name: string, };

export type Overview = { host_count: number, totals: Counts, worst_hosts: Array<Host>, stale_hosts: Array<Host>, recent_changes: Array<Change>, };

export type Owner = { id: number, name: string, };

export type PackageDetail = { ecosystem: string, name: string, upstream: UpstreamDetail | null, rows: Array<PackageRow>, };

export type PackagePage = { packages: Array<PackageSummary>, next_cursor: string | null, };

export type PackageRow = { host_id: number, host_name: string, environment: string | null, 
/**
 * The viewer owns the host, so they may set rules on it.
 */
viewer_owns: boolean, source_id: number, source: string, version: string, latest: string | null, latest_in_major: string | null, drift: Drift, releases_behind: number | null, behind_since: string | null, counted: boolean, };

export type PackageSummary = { ecosystem: string, name: string, hosts: number, sources: number, counts: Counts, worst_drift: Drift, };

export type Paging = { limit?: number, cursor?: string, };

export type ProfileChanges = { name?: string, 
/**
 * An IANA name such as `Europe/Berlin`.
 */
time_zone?: string, password?: string, 
/**
 * Required with `password`.
 */
current_password?: string, };

export type Relation = "mine" | "co-owned" | "public";

export type Removal = { 
/**
 * Takes over the hosts the removed user solely owns.
 */
successor?: number, };

export type ResetLink = { 
/**
 * Shown once; it works for one hour.
 */
link: string, };

export type ResolverRun = { started_at: string, finished_at: string, checked: number, errors: number, };

export type RotatedToken = { 
/**
 * Shown once; only its hash is stored.
 */
token: string, install_command: string, };

export type RuleChanges = { effect?: Effect | null, 
/**
 * An empty reason clears it.
 */
reason?: string | null, };

export type RuleDetail = { id: number, ecosystem: string, package: string, effect: Effect, scope: ScopeDetail, reason: string | null, author: Owner, created_at: string, 
/**
 * Installed rows on hosts the viewer can see that this rule decides.
 */
affects: number, 
/**
 * The viewer is the author or owns the scoped host.
 */
can_edit: boolean, };

export type ScopeDetail = { "kind": "owned" } | { "kind": "environment", name: string, } | { "kind": "host", id: number, name: string, } | { "kind": "source", id: number, host_id: number, host_name: string, label: string, };

export type Status = { 
/**
 * `None` until the resolver has finished its first run.
 */
resolver: ResolverRun | null, 
/**
 * Packages on visible hosts whose last registry lookup failed.
 */
upstream_errors: number, 
/**
 * Emails waiting to be sent or retried.
 */
outbox_queued: number, 
/**
 * Emails that failed for 24 hours and will not be tried again.
 */
outbox_given_up: number, };

export type Timing = "immediate" | "daily" | "weekly";

export type UpstreamDetail = { status: UpstreamStatus, error: string | null, 
/**
 * The registry's own pointer, else the highest stable release.
 */
latest: string | null, latest_tag: string | null, latest_released_at: string | null, checked_at: string, ok_at: string | null, };

export type UpstreamState = { status: UpstreamStatus, checked_at: string, };

export type UpstreamStatus = "ok" | "not_found" | "error";

export type User = { id: number, email: string, name: string, is_admin: boolean, time_zone: string, };

export type UserChanges = { name?: string, is_admin?: boolean, 
/**
 * Disabling also signs the user out everywhere.
 */
disabled?: boolean, };

export type UserSearch = { 
/**
 * Case-insensitive substring of the name or email.
 */
q?: string, };

export type UserSummary = { id: number, name: string, email: string, };

export type VersionRange = string;
