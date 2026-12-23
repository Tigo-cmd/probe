# Hosting the probe licence server

About 15 minutes. You need a small Linux server and a web address for it.
The install script does the rest.

## 1. Get a server

Any Ubuntu 24.04 or Debian 12 server with a public IP address works. The
licence server needs very little: the smallest plan is plenty.

| Provider | Plan | Cost |
|---|---|---|
| Hetzner Cloud | CX22 (or the cheapest ARM plan) | about €4 a month |
| DigitalOcean | Basic droplet, 1 GB | about $6 a month |
| Contabo | Cloud VPS S | about €5 a month |
| Oracle Cloud | Always Free ARM instance | free, but sign-up needs a card and can be slow |

When creating it, choose **Ubuntu 24.04** and add your SSH key or a root
password. Note the server's **IP address**.

If the provider has a firewall, allow ports **22**, **80** and **443**.

## 2. Get a free web address (DuckDNS)

1. Go to <https://www.duckdns.org> and sign in (with GitHub or Google).
2. Type a name, for example `probe-licence`, and press **add domain**.
3. In the **current ip** box, put your server's IP address and press **update ip**.

Your address is now `probe-licence.duckdns.org` (with your chosen name).
If you own a domain, use a name on it instead, such as
`licence.yourdomain.com`, pointed at the server's IP with an A record.

## 3. Run the install script on the server

Connect to the server (on Windows use PowerShell; on a Mac or Linux, Terminal):

```sh
ssh root@YOUR-SERVER-IP
```

Then run, with your address in place of the example:

```sh
curl -fsSL https://raw.githubusercontent.com/Tigo-cmd/probe/main/deploy/licence/install.sh -o install.sh
sudo bash install.sh probe-licence.duckdns.org
```

The first run builds the server from source if no ready-made build exists
yet, which takes about 10 minutes. At the end it prints two lines:

```
LICENCE_SERVER:     https://probe-licence.duckdns.org
LICENCE_PUBLIC_KEY: rDdzuAN7r1gH…
```

**Send those two lines** to be built into probe. The public key is safe to
share; the signing key never leaves the server.

## 4. Issue keys

On the server:

```sh
sudo probe-keys issue pro --days 7 --note "7-day pass, Ade, transfer 12 Jan"
sudo probe-keys issue pro --days 30 --note "monthly"
sudo probe-keys issue pro --days 365 --note "yearly"
sudo probe-keys issue shop --days 30 --computers 5 --note "Ikeja Repairs, 1 technician"
sudo probe-keys list
sudo probe-keys extend ID --days 30      # a renewal
sudo probe-keys revoke ID                # a refund or abuse
```

Each key is shown once: send it to the buyer on WhatsApp straight away.

## 5. Keep the backups safe

Every day the server copies the key database and the signing key to
`/var/backups/probe-licence`. Copy that folder off the server now and then,
for example from your own computer:

```sh
scp -r root@YOUR-SERVER-IP:/var/backups/probe-licence ./probe-licence-backup
```

**If the signing key is lost, every copy of probe needs a new release** with
a new public key, and every customer needs a new key. Keep a copy somewhere
other than the server (a USB stick, a password manager).

## Checking on it

```sh
systemctl status probe-licence      # the licence server
systemctl status caddy              # HTTPS
journalctl -u probe-licence -n 50   # recent log
curl https://probe-licence.duckdns.org/v1/health    # should print: ok
```

Running the install script again is safe: it keeps the signing key and the
key database, and updates the settings.
