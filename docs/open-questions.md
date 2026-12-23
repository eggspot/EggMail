# Open questions

Settled questions are in [decisions.md](decisions.md). This page has only what is open.

## Waiting for the owner

1. **An address and port 25.** Which server and public address will send, who opens outbound port 25 and sets the reverse DNS ([go-live checklist, step 1](go-live-checklist.md#1-deploy-on-a-server-with-a-public-ip)).
2. **A shared domain for AI addresses.** People without a domain can get an address in one the operator offers. It should not be the domain the company itself uses, because a stranger's misuse would hurt its reputation.
3. **Microsoft sign-in for imports.** Importing from Outlook.com and Microsoft 365 needs an app registered with Microsoft; without it only password-based accounts and archives can be imported.
4. **Code signing.** The downloads are attested, not signed. Windows and macOS warn about unsigned programs; certificates cost money.
5. **A cloud key service for `Secrets:KeyProtection=Kms`.** Today the wrapping key comes from a file or the environment. AWS, Azure or Google would each need code and an account to test with. Any other `Secrets:KmsProvider` stops the start.
6. **`History:Mode=Full` as the default with SQLite.** It writes more than `StatsOnly` and keeps content of sent mail for 7 days. The cost has not been measured for the Rust server.
7. **More connections kept open per destination.** `Delivery:MaxIdleConnectionsPerTarget` is 2 while up to 20 deliveries may run at once, so under load most open a new connection. More would save handshakes and hold more idle connections at the same receiver. It needs a trial with real receivers.

## Behaviour that could be decided differently

- **Bounces of forwarded mail** end at EggMail and are not sent to the first sender, who is often forged.
- **Forwarding mail that failed its sender's DMARC** is allowed for foreign domains; the receiver judges it. Alternatives: ask each target for its consent, or forward only what passed.
- **Forwards count against the tenant's sending limits,** so a flood of received mail can use them up.
- **Attachment links in webhooks** need a key with `inbound:read`; links that work without one would make a leaked webhook as bad as leaked mail.
- **Mail from a linked home server to an address of the same domain at the gateway** takes the way through the domain's MX, like mail between two mailboxes.
- **"Require TLS"** is set by the operator per receiving domain, not by tenants.

## Not built

| What | Why it could matter |
|---|---|
| Reports to domains whose mail was received (DMARC aggregate) | Good manners of a large receiver. It is mail to strangers on behalf of tenants, so it needs an opt-in |
| PROXY protocol | Load balancers that cannot pass on the client's address. Without it SPF and limits see the balancer |
| `List-Unsubscribe` made by the server, and its one-click endpoint | Gmail and Yahoo ask bulk senders for it. An application can set the headers itself |
| Delay notices, `NOTIFY` and `RET` | Few senders use them |
| Holding and releasing single messages by an operator | Only cancelling exists |
| Ed25519 for DKIM | Few receivers check it |
| Simulated power loss for the SQLite sync modes | What is said about them comes from SQLite's documentation |
| A checklist for OWASP ASVS level 2 | The test map covers threats, not that list |
| Signed mail for bounces and TLS reports | Strict receivers could refuse them. The open point is which domain signs |

## Not confirmed

- The waiting times and retention of other providers mentioned in decisions come from their documentation or, where a decision says so, from search results.
- How Gmail, Outlook and Yahoo judge a new sender can only be learned by sending.
- The defaults for storage pressure (1,000 waiting, 100 ms) were chosen, not measured.
- The size examples in older decisions are models, not measurements.
