#!/bin/sh
# Installs the Priscus agent. The server serves this script at /install-agent.sh
# with the placeholder below replaced by its own public URL.
#
#   curl -fsSL https://priscus.internal/install-agent.sh | sudo sh -s -- --token prs_h_... [options]
#
# Options: --token TOKEN (required), --environment NAME (default "default"),
# --server URL, --apps /srv/a,/srv/b, --ca-file PATH, --minimal, --no-start
set -eu

server="__PRISCUS_SERVER__"
token=""
environment="default"
apps=""
ca_file=""
minimal=false
start=true

config_dir=/etc/priscus-agent
unit_dir=/etc/systemd/system
agent_user=priscus-agent

die() {
    echo "install-agent: $*" >&2
    exit 1
}

usage() {
    die "usage: install-agent.sh --token TOKEN [--environment NAME] [--server URL] [--apps a,b] [--ca-file PATH] [--minimal] [--no-start]"
}

while [ $# -gt 0 ]; do
    case $1 in
    --token | --environment | --server | --apps | --ca-file)
        [ $# -ge 2 ] || die "$1 needs a value"
        case $1 in
        --token) token=$2 ;;
        --environment) environment=$2 ;;
        --server) server=$2 ;;
        --apps) apps=$2 ;;
        --ca-file) ca_file=$2 ;;
        esac
        shift 2
        ;;
    --minimal)
        minimal=true
        shift
        ;;
    --no-start)
        start=false
        shift
        ;;
    *) usage ;;
    esac
done

[ -n "$token" ] || usage
[ "$(id -u)" -eq 0 ] || die "run as root, for example with sudo"
[ -z "$ca_file" ] || [ -r "$ca_file" ] || die "cannot read $ca_file"
server=${server%/}

case $(uname -m) in
x86_64) arch=x86_64 ;;
aarch64 | arm64) arch=aarch64 ;;
*) die "unsupported architecture $(uname -m)" ;;
esac

fetch() {
    if [ -n "$ca_file" ]; then
        curl -fsSL --cacert "$ca_file" -o "$2" "$1"
    else
        curl -fsSL -o "$2" "$1"
    fi
}

# On a host without systemd the agent is installed but scheduling is left to the admin.
if [ -d /run/systemd/system ] && command -v systemctl >/dev/null 2>&1; then
    has_systemd=true
else
    has_systemd=false
fi

workdir=$(mktemp -d)
trap 'rm -rf "$workdir"' EXIT

binary=priscus-agent-$arch
echo "Downloading $binary from $server"
fetch "$server/agent/$binary" "$workdir/$binary"
fetch "$server/agent/SHA256SUMS" "$workdir/SHA256SUMS"
(cd "$workdir" && sha256sum --check --ignore-missing --status SHA256SUMS) ||
    die "checksum mismatch for $binary"
install -m 0755 "$workdir/$binary" /usr/local/bin/priscus-agent.new
mv /usr/local/bin/priscus-agent.new /usr/local/bin/priscus-agent

if ! id "$agent_user" >/dev/null 2>&1; then
    useradd --system --no-create-home --shell /usr/sbin/nologin "$agent_user"
fi
# Membership in docker is root-equivalent; it is what lets the agent list containers.
if ! $minimal && getent group docker >/dev/null 2>&1; then
    usermod -aG docker "$agent_user"
fi

mkdir -p "$config_dir"
if [ -n "$ca_file" ]; then
    install -m 0644 "$ca_file" "$config_dir/ca.pem"
fi
(
    umask 027
    {
        echo "server = \"$server\""
        echo "token = \"$token\""
        echo "environment = \"$environment\""
        if [ -n "$ca_file" ]; then
            echo "ca_file = \"$config_dir/ca.pem\""
        fi
        if [ -n "$apps" ]; then
            paths=$(echo "$apps" | sed 's/[^,][^,]*/"&"/g')
            echo
            echo "[apps]"
            echo "paths = [$paths]"
        fi
    } >"$config_dir/agent.toml.new"
)
chown "root:$agent_user" "$config_dir/agent.toml.new"
chmod 0640 "$config_dir/agent.toml.new"
mv "$config_dir/agent.toml.new" "$config_dir/agent.toml"

if ! $has_systemd; then
    cat <<MSG
Installed /usr/local/bin/priscus-agent and $config_dir/agent.toml.
systemd was not found, so nothing is scheduled. Run it once with:
  sudo -u $agent_user /usr/local/bin/priscus-agent run
and schedule it, for example with this line in /etc/cron.d/priscus-agent:
  17 */6 * * * $agent_user /usr/local/bin/priscus-agent run
MSG
    exit 0
fi

cat >"$unit_dir/priscus-agent.service" <<'UNIT'
[Unit]
Description=Priscus agent: report installed packages and apps
Documentation=https://github.com/ssadras/Priscus
After=network-online.target
Wants=network-online.target

[Service]
Type=oneshot
User=priscus-agent
ExecStart=/usr/local/bin/priscus-agent run
TimeoutStartSec=30min

# Reading other users' /proc entries and app directories needs these two;
# install-agent.sh --minimal removes them with a drop-in.
AmbientCapabilities=CAP_SYS_PTRACE CAP_DAC_READ_SEARCH
CapabilityBoundingSet=CAP_SYS_PTRACE CAP_DAC_READ_SEARCH
NoNewPrivileges=yes
# The agent only reads, and lists services with systemctl and dpkg-query, which this filter
# also covers. /proc stays fully visible: other users' processes are what it looks at.
ProtectSystem=strict
ProtectHome=read-only
ReadOnlyPaths=/
PrivateTmp=yes
PrivateDevices=yes
ProtectKernelTunables=yes
ProtectKernelModules=yes
ProtectKernelLogs=yes
ProtectControlGroups=yes
ProtectClock=yes
ProtectHostname=yes
RestrictAddressFamilies=AF_UNIX AF_INET AF_INET6
RestrictNamespaces=yes
RestrictRealtime=yes
RestrictSUIDSGID=yes
LockPersonality=yes
MemoryDenyWriteExecute=yes
SystemCallArchitectures=native
SystemCallFilter=@system-service
UMask=0077
UNIT
cat >"$unit_dir/priscus-agent.timer" <<'UNIT'
[Unit]
Description=Run the Priscus agent every 6 hours

[Timer]
OnBootSec=5min
OnUnitActiveSec=6h
RandomizedDelaySec=15min
Persistent=true

[Install]
WantedBy=timers.target
UNIT

dropin_dir=$unit_dir/priscus-agent.service.d
if $minimal; then
    mkdir -p "$dropin_dir"
    printf '[Service]\nAmbientCapabilities=\nCapabilityBoundingSet=\n' >"$dropin_dir/minimal.conf"
else
    rm -f "$dropin_dir/minimal.conf"
    rmdir "$dropin_dir" 2>/dev/null || true
fi

systemctl daemon-reload
systemctl enable --now priscus-agent.timer
if $start; then
    systemctl start priscus-agent.service ||
        die "first run failed, see: journalctl -u priscus-agent.service"
fi
echo "Priscus agent installed. Next run: systemctl list-timers priscus-agent.timer"
