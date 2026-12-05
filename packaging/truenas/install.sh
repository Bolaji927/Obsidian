#!/usr/bin/env bash
# Installs OpenBoard on TrueNAS SCALE 24.10 or later (HexOS included).
#
# Run it either way:
#   on the TrueNAS box itself (in an SSH session or System › Shell):
#     bash install.sh                 # finds your pool by itself
#     bash install.sh mypool          # or name it
#   from a Mac or Linux computer that can reach the box:
#     bash install.sh truenas_admin@192.168.1.20 [mypool]
#   add --public to also put it on the internet with Tailscale Funnel (sign-in required):
#     bash install.sh --public [mypool]
#
# What it does on the TrueNAS box:
#   1. creates the datasets <pool>/apps/openboard/data (owned by apps, 568) and .../tailscale
#   2. installs the custom app "openboard" from docker-compose.yml, with a fresh random access token
#   3. waits for Tailscale to start and prints the link that adds the box to your tailnet
#
# No Tailscale auth key is needed. Nothing secret is written to the repository. It needs sudo
# (truenas_admin has it). Running it again updates the app and keeps your data, with a new token.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
compose_url="https://raw.githubusercontent.com/Bolaji927/Obsidian/claude/openboard-linux/packaging/truenas/docker-compose.yml"

# --public anywhere turns on Tailscale Funnel.
public=0
args=()
for arg in "$@"; do
  if [[ "$arg" == "--public" ]]; then public=1; else args+=("$arg"); fi
done
set -- "${args[@]+"${args[@]}"}"

# The first argument is a host when it has an @ in it; otherwise everything happens right here.
host=""
if [[ "${1:-}" == *@* ]]; then
  host="$1"
  shift
fi
pool="${1:-}"

if [[ -z "$host" ]] && ! command -v midclt >/dev/null 2>&1; then
  echo "This computer isn't a TrueNAS box. Either run this on the TrueNAS (in an SSH session), or name it:" >&2
  echo "  bash install.sh truenas_admin@<truenas-address>" >&2
  exit 1
fi

if [[ -f "$here/docker-compose.yml" ]]; then
  compose="$(cat "$here/docker-compose.yml")"
else
  compose="$(curl -fsSL "$compose_url")"
fi

token="$(head -c 24 /dev/urandom | od -An -tx1 | tr -d " \n")"
compose="${compose//tskey-auth-REPLACE-ME/\"\"}"
compose="${compose//REPLACE-WITH-A-LONG-RANDOM-PASSWORD/$token}"
if [[ "$public" == 1 ]]; then
  # Funnel: Tailscale's servers forward https://openboard.<tailnet>.ts.net from the internet too.
  off='OPENBOARD_PUBLIC: "0"'
  on='OPENBOARD_PUBLIC: "1"'
  tcp='"TCP": { "443": { "HTTPS": true } },'
  funnel='"AllowFunnel": { "$${TS_CERT_DOMAIN}:443": true },'
  compose="${compose/"$off"/"$on"}"
  compose="${compose/"$tcp"/"$tcp $funnel"}"
fi
compose_b64="$(printf '%s' "$compose" | base64 | tr -d '\n')"

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

# The part that runs on the TrueNAS box, as root.
cat > "$work/remote.sh" <<REMOTE
set -euo pipefail
pool="$pool"
if [ -z "\$pool" ]; then
  pools=\$(zpool list -H -o name | grep -vx 'boot-pool' || true)
  if [ "\$(printf '%s\n' "\$pools" | grep -c .)" != 1 ]; then
    echo "Which pool should OpenBoard use? Run it again with one of these at the end:" >&2
    printf '  %s\n' \$pools >&2
    exit 1
  fi
  pool="\$pools"
fi
if ! zfs list "\$pool" >/dev/null 2>&1; then
  echo "There's no pool called '\$pool'. Pools: \$(zpool list -H -o name | tr '\n' ' ')" >&2
  exit 1
fi
base="\$pool/apps/openboard"
echo "Using pool \$pool: data goes to /mnt/\$base"
zfs create -p "\$base/data"
zfs create -p "\$base/tailscale"
chown 568:568 "/mnt/\$base/data"
chmod 700 "/mnt/\$base/tailscale"
echo "$compose_b64" | base64 -d | sed "s#/mnt/tank/apps/openboard#/mnt/\$base#g" > /tmp/openboard-compose.yml

if midclt call app.query '[["name","=","openboard"]]' | grep -q '"name"'; then
  echo "OpenBoard is already installed; updating it…"
  python3 -c 'import json; print(json.dumps({"custom_compose_config_string": open("/tmp/openboard-compose.yml").read()}))' > /tmp/openboard-call.json
  midclt call -j app.update openboard "\$(cat /tmp/openboard-call.json)" >/dev/null
else
  echo "Installing the app (downloading its images can take a minute)…"
  python3 -c 'import json; print(json.dumps({"app_name": "openboard", "custom_app": True, "custom_compose_config_string": open("/tmp/openboard-compose.yml").read()}))' > /tmp/openboard-call.json
  midclt call -j app.create "\$(cat /tmp/openboard-call.json)" >/dev/null
fi
rm -f /tmp/openboard-call.json /tmp/openboard-compose.yml /tmp/openboard-install.sh

echo "Waiting for Tailscale…"
for i in \$(seq 1 60); do
  ts=\$(docker ps -qf name=openboard-tailscale | head -n1)
  if [ -n "\$ts" ]; then
    if docker exec "\$ts" tailscale status >/dev/null 2>&1; then echo "Tailscale is signed in."; break; fi
    url=\$(docker logs "\$ts" 2>&1 | grep -o 'https://login.tailscale.com/[^ ]*' | tail -n1 || true)
    if [ -n "\$url" ]; then echo; echo "Open this link to add OpenBoard to your tailnet:"; echo "  \$url"; break; fi
  fi
  sleep 2
  if [ "\$i" = 60 ]; then echo "No sign-in link yet; see the tailscale container's logs (Apps › openboard › Logs)."; fi
done
docker ps --filter name=openboard --format '  {{.Names}}: {{.Status}}'
REMOTE

if [[ -z "$host" ]]; then
  echo "Installing OpenBoard on this TrueNAS…"
  if [[ "$(id -u)" == 0 ]]; then bash "$work/remote.sh"; else sudo bash "$work/remote.sh"; fi
else
  echo "Installing OpenBoard on $host…"
  # One SSH connection for both steps, so the password is asked for once.
  ssh_opts=(-o ControlMaster=auto -o "ControlPath=/tmp/openboard-ssh-%C" -o ControlPersist=120)
  scp -q "${ssh_opts[@]}" "$work/remote.sh" "$host:/tmp/openboard-install.sh"
  ssh -t "${ssh_opts[@]}" "$host" "sudo bash /tmp/openboard-install.sh"
  ssh "${ssh_opts[@]}" -O exit "$host" 2>/dev/null || true
fi

cat <<DONE

Done. Next:
  1. Open the Tailscale link above (if one was printed) and approve the "openboard" machine. In the
     Tailscale admin console, turn on MagicDNS and HTTPS Certificates, and disable key expiry for it.
  2. Browse to https://openboard.<your-tailnet>.ts.net (on your iPhone: Share › Add to Home Screen).
  3. Sign in with this access token (save it in your password manager; it isn't stored here):

       $token

     The first visit asks for it once, to create your user name and password. Keep it: it also resets
     a forgotten password. To change it later: Apps › openboard › Edit, OPENBOARD_TOKEN.
DONE
if [[ "$public" == 1 ]]; then
  cat <<PUBLIC

Public access (Tailscale Funnel) is on. For it to work, your tailnet's access controls must allow
Funnel for this machine (Tailscale admin console › Access controls: the "funnel" node attribute, which
new tailnets give all members). Then https://openboard.<your-tailnet>.ts.net opens from any browser.
Create your login before you share the address, and turn on two-step sign-in in Settings › Security….
PUBLIC
fi
