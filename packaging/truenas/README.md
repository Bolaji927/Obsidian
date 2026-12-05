# OpenBoard on TrueNAS, over Tailscale

This runs the OpenBoard server on your TrueNAS box and puts it on your tailnet at
`https://openboard.<your-tailnet>.ts.net`, with a real HTTPS certificate. Any device signed in to your
Tailscale account can open it: a laptop browser, or your iPhone, where you can add it to the Home Screen
so it opens full-screen like an app. Nothing is exposed to the internet.

Every device sees the same data. A change on your phone shows on your laptop within a second.

## The quick way: one command

SSH in to the TrueNAS box (turn SSH on under **System › Services**), or open **System › Shell** in its
web interface, and run:

```bash
curl -fsSLO https://raw.githubusercontent.com/Bolaji927/Obsidian/claude/openboard-linux/packaging/truenas/install.sh && bash install.sh
```

It finds your pool (or asks which one, if you have several), creates the datasets, installs the app with
a fresh random access token, and prints a Tailscale link: open it to add the box to your tailnet, so no
auth key is needed. Then do step 1's DNS settings below and go to step 4. Running it again updates the
app. From another computer instead: `bash install.sh truenas_admin@<truenas-address> [pool]`.

The rest of this page is the same thing by hand, in the TrueNAS web interface.

## What you need

- TrueNAS SCALE 24.10 (Electric Eel) or later; its apps run on Docker Compose.
- A Tailscale account, with the Tailscale app on the devices you'll use.

## 1. Prepare Tailscale

In the [Tailscale admin console](https://login.tailscale.com/admin):

1. **DNS**: turn on **MagicDNS** and **HTTPS Certificates**. Serve needs both to give
   `openboard.<tailnet>.ts.net` a certificate.
2. **Settings › Keys**: generate an **auth key**. Make it reusable, or make it one-off and turn off key
   expiry for the `openboard` machine after it joins (Machines › openboard › Disable key expiry), so it
   doesn't drop off your tailnet after 90 days.

Treat the key like a password: paste it into TrueNAS only, never into a file you commit.

## 2. Make two datasets

In **Datasets**, under your apps dataset (the file uses `tank/apps/openboard`; use your pool's name):

- `openboard/data` holds OpenBoard's data file and its daily backups. Set its owner to the
  **apps** user and group (568), so the server, which runs as that user, can write to it.
- `openboard/tailscale` holds the Tailscale machine's identity, so it keeps its name across restarts.

## 3. Install the app

**Apps › Discover Apps › ⋮ › Install via YAML**, name it `openboard`, and paste
[`docker-compose.yml`](docker-compose.yml). Change before saving:

- the two `/mnt/tank/apps/openboard/...` paths to your datasets;
- `TS_AUTHKEY` to the key from step 1;
- `OPENBOARD_TOKEN` to a long random password, or delete that line. Your tailnet is already private,
  so the token is an extra lock: the web app asks for it once per browser and remembers it;
- `TZ` to your time zone.

Once it starts, `openboard` shows up in your Tailscale machines list.

## 4. Open it

- **Laptop**: browse to `https://openboard.<your-tailnet>.ts.net`. The first time, it asks for the
  access token the installer printed (`OPENBOARD_TOKEN`), to create your login: a user name and a
  password. From then on you sign in with those. **Settings › Security…** turns on two-step sign-in and
  makes app tokens. You get the desktop layout: sidebar, board, and the task panel.
- **iPhone**: with Tailscale connected, open the same address in Safari, then tap **Share › Add to Home
  Screen**. It opens full-screen, with the phone layout: lanes one per screen (swipe, or tap a lane name
  above them), work items as full-screen sheets, the sidebar behind the button at the top left or a swipe
  from the left edge, and **+** for a new item. Hold a card for a moment to drag it; drag to the screen's
  edge to carry it to the next lane.

Your appearance settings (light or dark, accent, card style) are kept per device, while your work items
live on the server.

- **Linux desktop app**: Settings › Sync, enter `https://openboard.<your-tailnet>.ts.net` and an app
  token (Settings › Security… › New token in the web app), and Connect. **Copy** in the same tab moves the desktop's existing projects to the server.

## Moving your data in

From the Linux desktop app: connect it (above) and click **Copy** in Settings › Sync. From the Mac app:
File › Export, then in the web app open **Settings › Data › Import** and pick **Merge**. Or copy an existing `OpenBoard.sqlite` into
the `data` dataset while the app is stopped.

## Claude and other agents

The server has an MCP endpoint at `/api/mcp`, so you can ask Claude to add work items and modules to the
same data. On a computer on your tailnet, with Claude Code:

```bash
claude mcp add --transport http openboard https://openboard.<your-tailnet>.ts.net/api/mcp --header "Authorization: Bearer <an app token>"
```

Check it with `claude mcp list` (it shows "Connected"), then ask in plain words, such as "make a module
called Kitchen in HOME and add tasks for the tiles, the sink and the lights". Changes show in the web
app and the desktop apps within a second. Make the app token in the web app's **Settings › Security… › New token**, and revoke it there. Claude on
claude.ai and the phone apps can't reach a private tailnet, so this is for Claude Code and other MCP
clients on your own computers (or anywhere, with public access below).

## Public access (Tailscale Funnel)

To open OpenBoard from any browser, without Tailscale on that device (a work computer, a borrowed
phone), turn on Tailscale Funnel. It's free and needs no domain, router port, or certificate of your
own: Tailscale's servers pass `https://openboard.<your-tailnet>.ts.net` through to the box, encrypted
end to end, and your home address stays hidden.

1. **Create your login first.** Open the address on your tailnet and sign in once with the access token
   to choose a user name and password. Then in **Settings › Security…** turn on two-step sign-in.
2. **Allow Funnel in your tailnet.** In the Tailscale admin console, **Access controls**, the policy
   needs a `funnel` node attribute for the machine. Tailnets made since late 2023 have it for every
   member; otherwise add:

   ```json
   "nodeAttrs": [{ "target": ["autogroup:member"], "attr": ["funnel"] }]
   ```

3. **Turn it on for OpenBoard.** Run the installer again with `--public`:

   ```bash
   bash install.sh --public
   ```

   Or by hand, under **Apps › openboard › Edit**: set `OPENBOARD_PUBLIC` to `"1"`, and in the serve
   config add this line after the `"TCP"` line:

   ```json
   "AllowFunnel": { "${TS_CERT_DOMAIN}:443": true },
   ```

   (In the YAML the `$` is written twice, as on the line below it.)

With `OPENBOARD_PUBLIC` on, the server refuses to start without an access token or login. Once your login
exists, the server always wants your password: five wrong tries from one address lock that address out
for 15 minutes, and two-step sign-in means a stolen password alone isn't enough. Your tailnet devices
keep using the same address. To go private again, set `OPENBOARD_PUBLIC` back to `"0"`, remove the
`AllowFunnel` line, and update. To check it from outside, try the address on a phone with Wi-Fi and
Tailscale off.

Funnel is for browsers and the desktop app. Claude on claude.ai and the Claude phone apps connect to MCP
servers with OAuth sign-in, which OpenBoard doesn't offer yet, so use Claude Code with an app token.

## Agents and the command line

The `openboard` command is inside the container and works on the same data:

```bash
sudo docker exec -it $(sudo docker ps -qf name=openboard-openboard) openboard tasks WEB
```

Changes it makes appear in every open page within a second.

## Backups and updates

- A JSON export is written to `data/Backups` once a day; the last 14 are kept. Include the `openboard`
  datasets in your TrueNAS snapshot tasks too.
- To update: TrueNAS greys out **Update** for custom apps (that's for catalog apps), so pull the new
  image and restart the app from **System › Shell**:

  ```bash
  sudo midclt call -j app.pull_images openboard '{"redeploy": true}'
  ```

  Or: `sudo docker pull ghcr.io/bolaji927/openboard-server:latest`, then **Stop** and **Start** the app.
  The image is rebuilt by GitHub Actions on every change to the server. The "Version 1.0.0" TrueNAS
  shows is its own number for the custom app, not OpenBoard's.

## Without Tailscale

Remove the `tailscale` service and `network_mode`, add `ports: ["7420:7420"]` to `openboard`, and open
`http://<truenas-ip>:7420`. Set `OPENBOARD_TOKEN` in that case. The iPhone's Add to Home Screen still
works, but browsers treat plain HTTP as less trusted, and you can't reach it away from home.

## Troubleshooting

- **The page doesn't load**: check that Tailscale is connected on the device, and that the
  `openboard` machine shows as connected in the admin console. Look at the app's logs in TrueNAS.
- **Certificate error on first visit**: Tailscale fetches the certificate on the first HTTPS request;
  wait a few seconds and reload. Check that HTTPS Certificates is on (step 1).
- **"can't open /data/OpenBoard.sqlite"**: the `data` dataset isn't writable by user 568; fix its owner.
- **Image pull denied**: GitHub publishes new container packages as private. Open the package at
  `github.com/users/bolaji927/packages/container/openboard-server` › Package settings › Change
  visibility › Public (the image holds the app only, never your data), or add a GHCR login under
  **Apps › Configuration › Manage Container Images** with a token that can read packages.
