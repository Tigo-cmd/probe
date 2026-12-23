#!/usr/bin/env bash
# Set up the probe licence server on a fresh Ubuntu or Debian server.
#
#   sudo bash install.sh licence.example.com
#
# What it does, each step safe to run again:
#   1. installs the probe-licence program (a ready-made build from the latest
#      release when there is one, otherwise it builds it from source)
#   2. creates a "probe-licence" system user and /var/lib/probe-licence
#   3. creates the signing key once, and prints the public key to send on
#   4. runs the server on boot (systemd), listening only on this machine
#   5. puts Caddy in front for HTTPS, with a free Let's Encrypt certificate
#   6. backs up the key and the key database every day
#   7. adds "probe-keys", a short command for issuing licence keys
#
# The domain must already point at this server's IP address, and ports 80
# and 443 must be open, or the HTTPS certificate cannot be issued.

set -euo pipefail

DOMAIN="${1:-}"
if [ -z "$DOMAIN" ]; then
  echo "usage: sudo bash install.sh YOUR-DOMAIN   (for example probe-licence.duckdns.org)" >&2
  exit 64
fi
if [ "$(id -u)" -ne 0 ]; then
  echo "Run this with sudo." >&2
  exit 1
fi

REPO="https://github.com/Tigo-cmd/probe"
DATA=/var/lib/probe-licence
BIN=/usr/local/bin/probe-licence
SVC=probe-licence
PORT=8650
export DEBIAN_FRONTEND=noninteractive

say() { printf '\n==> %s\n' "$*"; }

say "Installing system packages"
apt-get update -qq
apt-get install -y -qq curl ca-certificates git sqlite3 >/dev/null

# ---------------------------------------------------------------- 1. program
if [ ! -x "$BIN" ]; then
  arch="$(dpkg --print-architecture)" # amd64 or arm64
  url="$REPO/releases/latest/download/probe-licence-linux-$arch.tar.gz"
  say "Getting probe-licence"
  if curl -fsSL "$url" -o /tmp/probe-licence.tar.gz 2>/dev/null; then
    tar -xzf /tmp/probe-licence.tar.gz -C /usr/local/bin probe-licence
    rm -f /tmp/probe-licence.tar.gz
  else
    say "No ready-made build for $arch yet: building from source (about 10 minutes)"
    apt-get install -y -qq build-essential pkg-config >/dev/null
    # Small servers run out of memory while compiling: add swap if needed.
    mem_mb=$(awk '/MemTotal/ {print int($2/1024)}' /proc/meminfo)
    if [ "$mem_mb" -lt 2000 ] && ! swapon --show | grep -q .; then
      fallocate -l 2G /swapfile && chmod 600 /swapfile && mkswap /swapfile >/dev/null && swapon /swapfile
      grep -q '^/swapfile' /etc/fstab || echo '/swapfile none swap sw 0 0' >> /etc/fstab
    fi
    if ! command -v cargo >/dev/null; then
      curl -fsSL https://sh.rustup.rs | sh -s -- -y --profile minimal >/dev/null
    fi
    # shellcheck disable=SC1091
    . "$HOME/.cargo/env"
    src=$(mktemp -d)
    git clone -q --depth 1 "$REPO" "$src"
    # Lighter build settings, so it fits on a 1 GB server.
    (cd "$src" && CARGO_PROFILE_RELEASE_LTO=false CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16 \
      cargo build -q --release -p probe-licence --features server)
    install -m 755 "$src/target/release/probe-licence" "$BIN"
    rm -rf "$src"
  fi
fi
"$BIN" help >/dev/null

# ----------------------------------------------------------- 2. user, folder
if ! id "$SVC" >/dev/null 2>&1; then
  useradd --system --home "$DATA" --shell /usr/sbin/nologin "$SVC"
fi
install -d -o "$SVC" -g "$SVC" -m 700 "$DATA"

# ------------------------------------------------------------ 3. signing key
if [ ! -f "$DATA/licence-signing.key" ]; then
  say "Creating the signing key"
  (cd "$DATA" && runuser -u "$SVC" -- "$BIN" keygen --signing-key "$DATA/licence-signing.key") \
    | tee /root/probe-licence-public-key.txt
fi

# ------------------------------------------------------------ 4. the service
say "Starting the licence server"
cat > /etc/systemd/system/$SVC.service <<EOF
[Unit]
Description=probe licence server
After=network-online.target
Wants=network-online.target

[Service]
User=$SVC
Group=$SVC
WorkingDirectory=$DATA
ExecStart=$BIN serve --db $DATA/probe-licence.sqlite3 --signing-key $DATA/licence-signing.key --listen 127.0.0.1:$PORT
Restart=on-failure
RestartSec=3
NoNewPrivileges=true
ProtectSystem=strict
ProtectHome=true
ReadWritePaths=$DATA
PrivateTmp=true

[Install]
WantedBy=multi-user.target
EOF
systemctl daemon-reload
systemctl enable --now "$SVC" >/dev/null
systemctl restart "$SVC"

# --------------------------------------------------------------- 5. HTTPS
if ! command -v caddy >/dev/null; then
  say "Installing Caddy for HTTPS"
  if ! apt-get install -y -qq caddy >/dev/null 2>&1; then
    apt-get install -y -qq debian-keyring debian-archive-keyring apt-transport-https gnupg >/dev/null
    curl -1sLf 'https://dl.cloudsmith.io/public/caddy/stable/gpg.key' \
      | gpg --dearmor --yes -o /usr/share/keyrings/caddy-stable-archive-keyring.gpg
    curl -1sLf 'https://dl.cloudsmith.io/public/caddy/stable/debian.deb.txt' \
      > /etc/apt/sources.list.d/caddy-stable.list
    apt-get update -qq
    apt-get install -y -qq caddy >/dev/null
  fi
fi
cat > /etc/caddy/Caddyfile <<EOF
$DOMAIN {
	reverse_proxy 127.0.0.1:$PORT
}
EOF
systemctl enable caddy >/dev/null
systemctl restart caddy
if command -v ufw >/dev/null && ufw status | grep -q "Status: active"; then
  ufw allow 80/tcp >/dev/null
  ufw allow 443/tcp >/dev/null
fi

# -------------------------------------------------------------- 6. backups
cat > /etc/cron.daily/probe-licence-backup <<EOF
#!/bin/sh
# Daily copy of the licence database and signing key. Copy these off the
# server too: losing the signing key means releasing a new app.
set -e
dir=/var/backups/probe-licence
install -d -m 700 "\$dir"
sqlite3 $DATA/probe-licence.sqlite3 ".backup '\$dir/probe-licence-\$(date +%F).sqlite3'"
cp $DATA/licence-signing.key "\$dir/licence-signing.key"
find "\$dir" -name 'probe-licence-*.sqlite3' -mtime +30 -delete
EOF
chmod 755 /etc/cron.daily/probe-licence-backup

# ------------------------------------------------------------ 7. probe-keys
cat > /usr/local/bin/probe-keys <<EOF
#!/bin/sh
# Issue and manage probe licence keys: probe-keys issue pro --days 7
exec runuser -u $SVC -- $BIN "\$@" --db $DATA/probe-licence.sqlite3
EOF
chmod 755 /usr/local/bin/probe-keys

# ----------------------------------------------------------------- check
say "Checking the server"
ok=""
for _ in $(seq 1 30); do
  if curl -fsS "https://$DOMAIN/v1/health" >/dev/null 2>&1; then ok=yes; break; fi
  sleep 2
done

echo
if [ -n "$ok" ]; then
  echo "Done. The licence server is live at https://$DOMAIN"
else
  echo "The server is running, but https://$DOMAIN did not answer yet."
  echo "Check that $DOMAIN points at this server and that ports 80 and 443 are open,"
  echo "then run: systemctl status caddy   and   journalctl -u caddy -n 50"
fi
echo
echo "Send these two lines to be built into probe:"
echo "  LICENCE_SERVER:     https://$DOMAIN"
echo "  LICENCE_PUBLIC_KEY: $(grep -A2 'Public key' /root/probe-licence-public-key.txt 2>/dev/null | tail -1 | tr -d ' ')"
echo
echo "Issue a key:   sudo probe-keys issue pro --days 7 --note \"7-day pass, from Ade\""
echo "List keys:     sudo probe-keys list"
echo "Backups:       /var/backups/probe-licence (copy them somewhere else too)"
