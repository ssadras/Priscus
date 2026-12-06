// Written by tests/types.rs. Do not edit by hand.

export type Accepted = { host: string, };

export type Access = "owned" | "public";

export type AppliedRule = { id: number, 
/**
 * `ignore`, `pin` or `snooze`.
 */
effect: string, range: string | null, };

export type Change = { at: string, host_id: number, host_name: string, source: string, ecosystem: string, package: string | null, 
/**
 * `added`, `removed`, `upgraded`, `downgraded`, `source_added` or `source_removed`.
 */
kind: string, from_version: string | null, to_version: string | null, };

export type CollectorError = { scope: string, message: string, };

export type Counts = { current: number, patch: number, minor: number, major: number, unknown: number, };

export type Drift = "current" | "patch" | "minor" | "major" | "unknown";

export type Ecosystem = { id: string, label: string, };

export type Enrolled = { host: Host, 
/**
 * Shown once; only its hash is stored.
 */
token: string, install_command: string, };

export type Filters = { environment?: string, access?: Relation, ecosystem?: string, drift?: Drift, };

export type Host = { id: number, name: string, hostname: string | null, 
/**
 * Unset until the first report names one.
 */
environment: string | null, access: Access, relation: Relation, owners: Array<Owner>, created_at: string, last_report_at: string | null, stale: boolean, reboot_required: boolean | null, agent_version: string | null, arch: string | null, os_name: string | null, os_version: string | null, kernel_running: string | null, kernel_latest: string | null, counts: Counts, errors: Array<CollectorError>, };

export type HostChanges = { name?: string, access?: Access, };

export type HostPackages = { host: Host, sources: Array<HostSource>, };

export type HostSource = { id: number, kind: string, ecosystem: string, container: string | null, app: string | null, location: string, error: string | null, counts: Counts, packages: Array<InstalledPackage>, };

export type InstalledPackage = { installed_id: number, name: string, version: string, latest: string | null, latest_in_major: string | null, drift: Drift, releases_behind: number | null, behind_since: string | null, direct: boolean | null, rule: AppliedRule | null, counted: boolean, upstream: UpstreamState | null, };

export type LoginRequest = { email: string, password: string, };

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

export type Overview = { host_count: number, totals: Counts, worst_hosts: Array<Host>, stale_hosts: Array<Host>, recent_changes: Array<Change>, };

export type Owner = { id: number, name: string, };

export type PackageDetail = { ecosystem: string, name: string, upstream: UpstreamDetail | null, rows: Array<PackageRow>, };

export type PackagePage = { packages: Array<PackageSummary>, next_cursor: string | null, };

export type PackageRow = { host_id: number, host_name: string, source: string, version: string, latest: string | null, latest_in_major: string | null, drift: Drift, releases_behind: number | null, behind_since: string | null, counted: boolean, };

export type PackageSearch = { 
/**
 * Case-insensitive substring of the package name.
 */
q?: string, ecosystem?: string, drift?: Drift, limit?: number, cursor?: string, };

export type PackageSummary = { ecosystem: string, name: string, hosts: number, sources: number, counts: Counts, worst_drift: Drift, };

export type Relation = "mine" | "co-owned" | "public";

export type ResolverRun = { started_at: string, finished_at: string, checked: number, errors: number, };

export type Status = { 
/**
 * `None` until the resolver has finished its first run.
 */
resolver: ResolverRun | null, 
/**
 * Packages on visible hosts whose last registry lookup failed.
 */
upstream_errors: number, };

export type UpstreamDetail = { status: UpstreamStatus, error: string | null, 
/**
 * The registry's own pointer, else the highest stable release.
 */
latest: string | null, latest_tag: string | null, latest_released_at: string | null, checked_at: string, ok_at: string | null, };

export type UpstreamState = { status: UpstreamStatus, checked_at: string, };

export type UpstreamStatus = "ok" | "not_found" | "error";

export type User = { id: number, email: string, name: string, is_admin: boolean, time_zone: string, };

export type UserSearch = { 
/**
 * Case-insensitive substring of the name or email.
 */
q?: string, };

export type UserSummary = { id: number, name: string, email: string, };
