---
title: Add devices by signing in through the browser (OIDC)
description: Connect a self-hosted controller to an OIDC identity provider; a device joins the network once someone signs in and approves it in the browser, with no enrollment token to copy.
---

Once this is set up, whoever adds a device no longer needs an enrollment token from the admin: they run `i3t login --controller https://join.example.com` on the device ("Sign in with browser" in the desktop app), the browser opens, they sign in with the company account, check the code shown on the device, click "Approve", and the device joins the network. Who may add devices to which network, and into which groups, is decided by the rules in your configuration; by default nobody may.

The feature is off by default. Without the configuration the controller opens no extra port and enrollment tokens work as before.

## Before you start

- An identity provider that speaks OIDC: Keycloak, Authentik, Authelia, Google, Microsoft Entra ID, Okta and others. Create a client there (confidential, authorization code flow) with the redirect URI `https://<join address>/login/callback`.
- A public HTTPS address, called the join address below (`https://join.example.com` in the examples). The controller's join entrance is plain HTTP; put it behind a reverse proxy that terminates TLS.
- The join entrance has only the request, sign-in and approval pages: the admin API, MCP and the web interface are not on that port, so it is safe to expose.

## Write the configuration

Save it as `/etc/i3t-controller/login.toml`, readable only by the controller's account (it holds the client secret):

```toml
# Where the join entrance listens: only the reverse proxy should reach it
listen = "127.0.0.1:20333"
# The address devices are given and browsers open
public_url = "https://join.example.com"
# Connections from these addresses are the reverse proxy: rate limits and records use the client address it writes in X-Forwarded-For
trusted_proxies = ["127.0.0.1"]

[oidc]
# Exactly the issuer in the provider's discovery document (a trailing / counts)
issuer = "https://auth.example.com/realms/corp"
client_id = "ice3tier"
# The client secret in its own file (relative to this file); client_secret = "…" also works
client_secret_file = "oidc-secret"
# Default ["email", "profile"]; to allow by group, add the scope that makes the provider send a groups claim
scopes = ["email", "profile", "groups"]
# Name shown on the sign-in page
name = "Company account"
# If the provider uses its own CA: trust only these certificates
# ca_file = "/etc/i3t-controller/idp-ca.pem"

# Rules: anyone matching one of the entries may add devices to network; devices go into groups.
[[allow]]
network = "office"
groups = ["laptops"]
email_domains = ["example.com"]

[[allow]]
network = "lab"
emails = ["alice@example.com"]
subjects = ["f3a1c2d4-…"]
claim_groups = ["ops"]
```

- Emails and email domains count only when the provider says the email is verified (`email_verified`); `email_domains` does not include subdomains.
- People are identified by the provider's `(issuer, sub)`. The operation log displays a verified email address when available and otherwise uses `sub`. Signing in grants no admin rights on the controller.
- Configure networks and groups by name. At approval the controller records the network and group IDs shown on the review page. It checks them again at token collection and registration. A change in the approved scope, a group rename or a replacement group with the same name requires a new request.
- Requests wait up to 10 minutes for approval. After approval, registration must finish within two minutes and before the ID token expires. Polling never extends this deadline. Only one approval can be active per device public key.
- The controller checks local rules against claims recorded at sign-in. Account suspension and group removal at the provider do not sync in real time. To stop an enrollment immediately, cancel the request on the controller.
- With a mistake in the configuration the controller does not start; the log says what is wrong.

## Start

Add `--login-config` (or the environment variable `I3T_LOGIN_CONFIG`) to the usual arguments:

```sh
i3t-controller --data-dir /var/lib/i3t-controller --public-addr ctl.example.com:20331 \
  --login-config /etc/i3t-controller/login.toml
```

With Docker, put a `compose.override.yaml` next to `compose.yaml` that mounts the configuration and publishes the entrance on this machine:

```yaml
services:
  controller:
    environment:
      I3T_LOGIN_CONFIG: /etc/i3t-controller/login.toml
    volumes:
      - ./login:/etc/i3t-controller:ro
    ports:
      - "127.0.0.1:20333:20333"
```

Inside the container `listen` must be `0.0.0.0:20333`. The log line "浏览器入网的入口已打开" with the callback address means it is up.

## Reverse proxy

Caddy:

```caddy
join.example.com {
    reverse_proxy 127.0.0.1:20333
}
```

nginx:

```nginx
server {
    listen 443 ssl;
    server_name join.example.com;
    # ssl_certificate …;

    location / {
        proxy_pass http://127.0.0.1:20333;
        proxy_set_header Host $host;
        proxy_set_header X-Forwarded-For $remote_addr;
    }
}
```

Give users the address configured as `public_url`. Both the CLI and desktop app check that the two verification links match its scheme, host and port. Have the trusted reverse proxy replace `X-Forwarded-For` or append the client IP it observed. The controller reads only the last address in the last header field.

For a join address such as `https://example.com/ice3tier`, have the reverse proxy strip the path prefix before forwarding requests. Keep the prefix in `public_url`. The login cookie then uses the path `/ice3tier/login`. Encode any semicolon in the prefix as `%3B`.

## Add a device

On the command line (on a Linux server this needs the operator role, or sudo):

```sh
i3t login --controller https://join.example.com
```

It shows the device name, the key fingerprint and a code, and opens the browser. On a server without a desktop add `--no-browser` and open the address it shows on any computer, then enter the code. `--can-relay` and `--can-exit` work as with `i3t join`.

In the desktop app, enter the join address on the "Join a network" page and click "Sign in with browser". If Core stops before registration, you can start the service or cancel the request. The app rechecks the approval and device key within the original deadline.

Each browser tab has its own review. After closing a tab or failing to sign in, you can use the same code again while the request is pending. Denying the request on the review page ends it.

Before submission to Core, Ctrl-C requests cancellation. If you don't receive confirmation, check the request on the controller. After submission, Ctrl-C only stops the CLI from waiting. Run `i3t status` to check the result.

If the registration reply is lost or saving the snapshot fails, Core checks with the original controller, even after a restart. The `enrollment.pending` file in the state directory contains only the controller details, device public key, registration digest and join options. Core retrieves a fresh snapshot if the original node still exists. If registration hasn't committed, the controller cancels that unused grant as part of the check. Once Core confirms that the device hasn't joined, you can apply again.

Run `i3t leave` before switching networks. This removes local network information and keeps the device key. To apply again on the same controller, have an administrator delete the old node first.

## Managing it

- The operation log records approvals (`login.approve`), denials (`login.deny`), administrator cancellations (`login.cancel`) and withdrawn approvals (`login.withdrawn`). Token and enrollment records also name the approver.
- `GET /api/v1/logins` returns requests in descending ID order, with a default of 100 and a maximum of 1,000. Use `?before=<last-id>&limit=100` for the next page. The API records `decided_at`, `issued_at`, `joined_at` and `ended_at` separately.
- A successful request goes through `pending`, `approved`, `issued` and `joined`. The other final states are `denied`, `cancelled`, `withdrawn` and `expired`. A request marked `joined` has a node on the controller. The device may still be syncing. The controller keeps request history for about 30 days. Clearing history leaves nodes intact.
- `POST /api/v1/logins/<id>/cancel` cancels an unfinished request and revokes its unused token. Revoking an unused token through the regular token management API also cancels the request. Polling cannot issue another token.
- Removing both `--login-config` and `I3T_LOGIN_CONFIG` and restarting closes the entrance, cancels pending requests and withdraws unfinished approvals. Manual tokens continue to work. If the startup review fails, browser enrollment stays disabled. Fix the database problem and restart the controller.
- Cancelling a completed request leaves its history intact. To revoke a device, delete its node. This also closes any unfinished requests for the same key. Existing nodes can reconnect independently of the identity provider.

## Troubleshooting

| You see | Cause and fix |
| --- | --- |
| The device says the address does not offer browser sign-in | The address is wrong, or the reverse proxy does not reach the entrance; `curl -X POST https://join.example.com/login/v1/start` should answer with JSON |
| The device says the certificate is not trusted | The join address's certificate is not from a public CA: add your CA to the device's system trust store |
| "The identity provider cannot be reached" in the browser | The controller cannot reach the issuer, or the issuer in the discovery document differs from the configured one; see the controller log. A self-signed provider needs `ca_file` |
| "Sign-in failed: the identity provider's answer did not verify" | Wrong client ID or secret, the redirect URI is not registered at the provider, or the clocks are far apart; the controller log has the details |
| "… may not add devices to any network" | No rule names this person: is the email verified, is the `groups` claim sent (needs its scope), are the network and group names right |
| "This sign-in has expired" | The ID token or browser session expired, the browser changed or cookies were blocked. Start again on the device. |
| The device says the request expired | Check the 10-minute approval window, the two-minute registration deadline and the ID token expiry. Run `i3t login` again. |
