# Building EggMail into your own product

For developers of a product whose customers should get mail: a shop system, a CRM, a hosting panel, a platform for schools. Your product stays in charge of customers, people and prices. EggMail runs the mail. The two talk over the [HTTP API](api.md); you do not need to change or fork EggMail.

| Your product | EggMail |
|---|---|
| a customer | a tenant |
| a person | a user of that tenant |
| a customer's domain | a domain, with the DNS records it needs |
| a person's or a team's address | a mailbox and its members |
| your sign-in | OpenID Connect |
| your invoice | usage per tenant, domain and mailbox and day |

Tenants, users and mailboxes can carry your own id as `externalId`, so you need not store ours: users and mailboxes are found with `?externalId=`, tenants under `/admin/tenants/by-external-id/`, domains by their name. Creating something with an id that exists answers `409` with the `id` of what is there, so a call that was cut off can simply be repeated.

## 1. Connect the two

An administrator makes an admin key once, with only the scopes you use:

```sh
curl https://mail.example.com/api/v1/admin/api-keys -b cookies -H "X-CSRF-Token: $CSRF" \
  -H 'content-type: application/json' \
  -d '{"name":"My product","scopes":["tenants","users","usage","domains","mailboxes"]}'
```

The key (`egma_...`) is shown once. It serves every tenant, so EggMail accepts it only from private networks, only directly and not through a proxy, and on a port of its own if you set `Api:AdminKeyPort`. Run the two next to each other, or set `Api:AdminKeyAllowedNetworks`. Whoever holds the scope `users` can open every mailbox: keep the key where you keep your database password.

Requests about one tenant name it in `X-Tenant-Id`.

## 2. A customer orders mail

```
PUT  /api/v1/admin/tenants/by-external-id/cust-1042    { "name": "Lan's Flowers", "quotaBytes": 107374182400 }
POST /api/v1/domains                  { "name": "lansflowers.example" }                      X-Tenant-Id: …
GET  /api/v1/domains/{id}/records     the DNS records to show
POST /api/v1/domains/{id}/verify      "check now"
```

The first call creates the tenant or brings it up to date, so you can send it as often as you like.

Show the records as they come: each has a type, a host, a value and whether it is required. If you manage the customer's DNS, create them yourself. A platform event tells you when the domain is verified, so you do not have to ask again and again.

A domain can be prepared before it is verified: mailboxes can be created, but nothing is sent or received yet.

## 3. People and mailboxes

```
POST /api/v1/admin/users              { "userName": "lan@lansflowers.example", "role": "member", "tenantId": "…", "externalId": "user-77" }
PUT  /api/v1/admin/users/{id}/external-logins/oidc     { "subject": "user-77" }
POST /api/v1/mailboxes                { "address": "lan@lansflowers.example", "displayName": "Lan",
                                        "members": [ { "userId": "…", "permission": "manage" } ] }        X-Tenant-Id: …
```

- `member` is right for people who only use mail. `tenant` users also manage the domains, mailboxes and keys of their tenant.
- Every user gets a password when created without one. If people sign in through you, do not show it to anyone.
- A shared mailbox (`info@`) is a mailbox with several members.
- Fewer calls: `POST /api/v1/people` creates the user, the mailbox and the membership together ([api.md](api.md#company-addition)).
- Your product may have a directory that speaks SCIM 2.0: let it create, change and disable people under `/scim/v2` with an API key of the tenant ([api.md](api.md#company-directory-scim-addition)).
- Someone leaves: remove the member, or disable the user. Sessions, app passwords, tokens and AI connections stop at once or within seconds.
- `DELETE /mailboxes/{id}` can be undone for 30 days. `DELETE /domains/{id}` is refused while there are mailboxes, unless you add `?purgeMailboxes=true`, which cannot be undone.

## 4. Let people in

**In a browser:** make your product an OpenID Connect provider, or use the one you have, and set `Oidc:*` ([operations.md](operations.md#signing-in-through-another-service)). A link in your product to

```
https://mail.example.com/api/v1/session/oidc?returnTo=/mail/
```

opens the webmail without another password. People are matched by the `sub` you set in step 3, never by address.

**In your own app or pages:** ask for a token of the person who is using it, and call the [mail API](api.md#mail-addition) with it. It is the API the webmail uses, so your app can do everything the webmail does.

```
POST /api/v1/admin/users/{id}/access-tokens   { "expiresInSeconds": 900 }      → { "token": "egmt_…", "expiresAt": "…" }
```

Make the token on your server and hand it to the app; never put the admin key into an app. Get a new one when it ends.

How to build a mail screen:

1. `GET /mail/mailboxes` lists what the person may open, with a `changeSequence` for each.
2. Load folders and the first pages of conversations, and keep them on the device.
3. Hold `GET /mail/events` open while the app is in front. When a number is higher than yours, ask `GET /mail/mailboxes/{id}/changes?since=<yours>` and apply the answer. After a pause do the same with your last number. With `needsResync`, load the lists again.
4. Send with an idempotency key, so a lost answer never sends twice.
5. **Show HTML mail as a danger.** It is written by strangers. Use a view without scripts, with no access to your app or its cookies, and load outside pictures only when the person asks.

**In mail programs:** people make app passwords in the webmail, or you make one for them with `/admin/users/{id}/app-passwords`.

## 5. Know what happens

Set `Platform:Events:Url` and a secret, and EggMail posts a signed event for every tenant ([list](operations.md#admin-keys-for-a-platform)): a domain changed its state, mail arrived, a mailbox is nearly full, an AI waits for approval.

For push notifications use `mailbox.message.received`. It names the people to tell and has the sender, the subject and the first words. Send the push from your side: EggMail does not know devices.

Check the signature as described by [Standard Webhooks](https://github.com/standard-webhooks/standard-webhooks/blob/main/spec/standard-webhooks.md), answer with `2xx` quickly, and expect the same event twice: use `webhook-id` to see it.

## 6. Bill

`GET /admin/usage` gives the storage of every tenant now, and `GET /admin/usage/daily?by=mailbox` the total at the end of each day, with your ids. Read the days you have not read yet, once a day. If the server was off for longer, days can be missing: carry the last one forward. `quotaBytes` on the tenant limits all its mailboxes together, and changing a plan is the `PUT` of step 2 again.

For the number of messages use `GET /stats?granularity=day` of the tenant, with the scope `read`.

## 7. A customer leaves

Suspend the tenant first (`PATCH /admin/tenants/{id}` with `"status": "suspended"`): keys, sessions and sending stop at once, other servers are asked to try again later, and everything can come back. To delete, remove the domains with `?purgeMailboxes=true`, then the users.

## Send mail of your product through it

Receipts and notices are ordinary API messages: `POST /messages` with a key of the tenant, an `Idempotency-Key`, and webhooks for what happened to them ([api.md](api.md#sending)).

## Several environments

Give every environment its own EggMail, its own domains, and with object storage its own bucket or prefix. Never point two servers at one bucket and prefix.

## Checklist

- [ ] The admin key has only the scopes you use and is stored as a secret.
- [ ] The admin port is not reachable from outside.
- [ ] Calls can be repeated: `externalId` for objects, idempotency keys for messages.
- [ ] A person who is disabled in your product is disabled here, in the same step.
- [ ] Event signatures are checked and repeated events are ignored.
- [ ] HTML mail is shown without scripts and without access to your page.
- [ ] Tokens stay out of logs and addresses.
- [ ] You have tried what happens when EggMail is away for ten minutes.
