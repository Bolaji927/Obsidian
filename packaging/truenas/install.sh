#!/usr/bin/env bash
# Installs OpenBoard on a TrueNAS SCALE box (24.10 or later) over SSH, from any Mac or Linux computer
# that can reach it.
#
#   ./install.sh truenas_admin@truenas.local            # pool "tank"
#   ./install.sh truenas_admin@192.168.1.20 mypool       # another pool
#
# What it does, on the TrueNAS box:
#   1. creates the datasets <pool>/apps/openboard/data (owned by apps, 568) and .../tailscale
#   2. installs the custom app "openboard" from docker-compose.yml next to this script, with a fresh
#      random access token for the web app
#   3. waits for Tailscale to start and prints the link that adds the box to your tailnet
#
# No Tailscale auth key is needed: you sign the machine in once with the printed link. Nothing secret is
# written to this computer or to the repository. The SSH user needs sudo (truenas_admin has it).
set -euo pipefail

host="${1:?usage: ./install.sh user@truenas-host [pool]}"
pool="${2:-tank}"
base="$pool/apps/openboard"
here="$(cd "$(dirname "$0")" && pwd)"
token="$(openssl rand -hex 24)"

compose="$(sed \
  -e "s#/mnt/tank/apps/openboard#/mnt/$base#g" \
  -e "s#TS_AUTHKEY: tskey-auth-REPLACE-ME#TS_AUTHKEY: \"\"#" \
  -e "s#OPENBOARD_TOKEN: REPLACE-WITH-A-LONG-RANDOM-PASSWORD#OPENBOARD_TOKEN: $token#" \
  "$here/docker-compose.yml")"

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
compose_b64="$(printf '%s' "$compose" | base64 | tr -d '\n')"

# The script that runs on the TrueNAS box, as root.
cat > "$work/remote.sh" <<REMOTE
set -euo pipefail
if ! zfs list "$pool" >/dev/null 2>&1; then echo "There's no pool called '$pool'." >&2; exit 1; fi
zfs create -p "$base/data"
zfs create -p "$base/tailscale"
chown 568:568 "/mnt/$base/data"
chmod 700 "/mnt/$base/tailscale"
echo "$compose_b64" | base64 -d > /tmp/openboard-compose.yml

if midclt call app.query '[["name","=","openboard"]]' | grep -q '"name"'; then
  echo "OpenBoard is already installed; updating it."
  python3 -c 'import json; print(json.dumps({"custom_compose_config_string": open("/tmp/openboard-compose.yml").read()}))' > /tmp/openboard-call.json
  midclt call -j app.update openboard "\$(cat /tmp/openboard-call.json)" >/dev/null
else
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

echo "Installing OpenBoard on $host (datasets under $base)…"
# One SSH connection for both steps, so the password is asked for once.
ssh_opts=(-o ControlMaster=auto -o "ControlPath=/tmp/openboard-ssh-%C" -o ControlPersist=120)
scp -q "${ssh_opts[@]}" "$work/remote.sh" "$host:/tmp/openboard-install.sh"
ssh -t "${ssh_opts[@]}" "$host" "sudo bash /tmp/openboard-install.sh"
ssh "${ssh_opts[@]}" -O exit "$host" 2>/dev/null || true

cat <<DONE

Done. Next:
  1. Open the Tailscale link above (if one was printed) and approve the "openboard" machine. In the
     Tailscale admin console, turn on MagicDNS and HTTPS Certificates, and disable key expiry for it.
  2. Browse to https://openboard.<your-tailnet>.ts.net (on your iPhone: Share › Add to Home Screen).
  3. Sign in with this access token (save it in your password manager; it isn't stored here):

       $token

     To change it later: Apps › openboard › Edit, OPENBOARD_TOKEN.
DONE
