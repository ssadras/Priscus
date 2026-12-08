#!/bin/sh
# Installs the Priscus server from an unpacked release tarball.
#
#   tar xzf priscus-server-<version>-<arch>.tar.gz
#   echo 'admin password' | sudo ./priscus-server-<version>-<arch>/deploy/install-server.sh \
#       --admin-email you@example.com --admin-name "Your Name"
#
# Safe to run again for an upgrade: the config and database are kept, and an administrator
# that already exists is left as it is.
set -eu

admin_email=""
admin_name=""

release_dir=$(cd "$(dirname "$0")/.." && pwd)
config_dir=/etc/priscus
data_dir=/var/lib/priscus
agents_dir=/usr/local/share/priscus/agents
server_user=priscus

die() {
    echo "install-server: $*" >&2
    exit 1
}

while [ $# -gt 0 ]; do
    case $1 in
    --admin-email | --admin-name)
        [ $# -ge 2 ] || die "$1 needs a value"
        if [ "$1" = --admin-email ]; then admin_email=$2; else admin_name=$2; fi
        shift 2
        ;;
    *) die "usage: install-server.sh [--admin-email EMAIL --admin-name NAME]  (password on stdin)" ;;
    esac
done

[ "$(id -u)" -eq 0 ] || die "run as root, for example with sudo"
[ -z "$admin_email" ] || [ -n "$admin_name" ] || die "--admin-email needs --admin-name"
[ -x "$release_dir/bin/priscus-server" ] || die "$release_dir is not an unpacked release"

if ! id "$server_user" >/dev/null 2>&1; then
    useradd --system --no-create-home --shell /usr/sbin/nologin "$server_user"
fi

install -d -m 0750 -o "$server_user" -g "$server_user" "$data_dir"
install -d -m 0755 "$config_dir" "$agents_dir"
if [ ! -e "$config_dir/server.toml" ]; then
    install -m 0640 -o root -g "$server_user" "$release_dir/deploy/server.example.toml" "$config_dir/server.toml"
    echo "Wrote $config_dir/server.toml: set public_url in it before enrolling hosts."
fi

# Replace by rename: a running binary cannot be overwritten in place.
install -m 0755 "$release_dir/bin/priscus-server" /usr/local/bin/priscus-server.new
mv /usr/local/bin/priscus-server.new /usr/local/bin/priscus-server
install -m 0644 "$release_dir"/share/agents/* "$agents_dir"
install -m 0644 "$release_dir/deploy/systemd/priscus-server.service" /etc/systemd/system/

server="runuser -u $server_user -- /usr/local/bin/priscus-server --config $config_dir/server.toml"
$server migrate
if [ -n "$admin_email" ]; then
    if $server user list | cut -f1 | grep -qixF -- "$admin_email"; then
        echo "User $admin_email already exists, leaving it as it is."
    else
        $server user add "$admin_email" --name "$admin_name" --admin
    fi
fi

if [ -d /run/systemd/system ] && command -v systemctl >/dev/null 2>&1; then
    systemctl daemon-reload
    systemctl enable priscus-server.service
    systemctl restart priscus-server.service
    echo "Priscus server is running."
else
    echo "systemd was not found. Start it with: sudo -u $server_user /usr/local/bin/priscus-server serve"
fi
