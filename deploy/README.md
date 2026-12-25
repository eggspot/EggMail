# Deployment files

Ready-made files for running EggMail with Docker Compose or on Kubernetes. The release workflow runs them against every image it
publishes ([docs/release.md](../docs/release.md#smoke-tests-deploysmoke)). What the settings mean is in the
[operations guide](../docs/operations.md); going live for the first time is a [checklist](../docs/go-live-checklist.md).

| You want | Use |
|---|---|
| One server, no database to look after | [Compose](#docker-compose) with `compose.yaml` (SQLite) |
| One server with PostgreSQL | [Compose](#docker-compose) with `compose.postgres.yaml` |
| A Kubernetes cluster, one replica | [`kubernetes/sqlite`](#kubernetes) |
| A Kubernetes cluster with your own PostgreSQL | [`kubernetes/postgres`](#kubernetes) |
| The whole mail service on k3s | [`kubernetes/k3s`](#k3s-the-whole-mail-service) |

## Docker Compose

```sh
cd deploy/compose
cp .env.example .env          # then edit it, see below
docker compose up -d
docker compose logs eggmail   # the dashboard password, printed once between "FIRST START" and "END OF THE ONE-TIME PASSWORD"
```

The first start creates everything it needs: the database in the volume `eggmail-data`, the keys, the first administrator and a
self-signed certificate. The dashboard is at `https://<your host>:8443`.

### The `.env` file

| Variable | What to put there |
|---|---|
| `EGGMAIL_HOSTNAME` | The name of the server. It must be the name in the reverse DNS (PTR) record of the address you send from |
| `EGGMAIL_IMAGE` | The image. There is no stable release yet: `:nightly` (the daily build of `main`) is the default here, `:v0.1.0-rc.2` the newest release candidate. Once there are stable releases, use a minor line (`:1.4`) or a digest, never a tag that moves |
| `EGGMAIL_ADMIN_USER` | Name of the first administrator |
| `EGGMAIL_ADMIN_PASSWORD` | Their password, at least 10 characters, without `$`. Empty: the server makes one and prints it once |
| `EGGMAIL_ACME_EMAIL` | Your address. Set, the server orders a trusted certificate for `EGGMAIL_HOSTNAME` and renews it. It also needs `compose.acme-http.yaml` or `CLOUDFLARE_API_TOKEN` |
| `CLOUDFLARE_API_TOKEN` | A Cloudflare token that may edit the DNS zone of the server: the certificate is then ordered through DNS and port 80 can stay closed |
| `EGGMAIL_DOMAINS` | Domains to send from, separated by commas. Their DNS records are written to the log and shown in the dashboard |
| `EGGMAIL_DB_PASSWORD` | Only for `compose.postgres.yaml`: the password of the database. Letters and digits only, because it becomes part of a connection string (`openssl rand -hex 24`) |
| `EGGMAIL_SPAM_FILTER_PASSWORD` | Only for `compose.spam-filter.yaml`: the password between EggMail and rspamd (`openssl rand -hex 24`) |

An empty value counts as not set. Any other setting of the operations guide goes under `environment:` of the `eggmail` service, with two
underscores for each colon: `Delivery:BounceDomain` is `Delivery__BounceDomain`. Put your changes in a `compose.override.yaml` or in a file
of your own that you add with `-f`, so an update of these files does not overwrite them.

### Adding parts

Each file below adds one thing to `compose.yaml` or `compose.postgres.yaml`. Name all of them on every command, or once in `.env` as
`COMPOSE_FILE=compose.postgres.yaml:compose.mailboxes.yaml:compose.spam-filter.yaml`.

| File | What it adds |
|---|---|
| `compose.postgres.yaml` | Used instead of `compose.yaml`: the same server with a PostgreSQL 17 beside it |
| `compose.mailboxes.yaml` | Mailboxes: receives mail on port 25, and serves mail apps on port 993. The webmail is at `https://<your host>:8443/mail/` |
| `compose.spam-filter.yaml` | rspamd, which checks the mail for mailboxes, and Valkey, which keeps what it has learned |
| `compose.virus-scan.yaml` | ClamAV, which looks for viruses in the mail for mailboxes. It needs about 2 GB of memory and some minutes for its first start |
| `compose.acme-http.yaml` | Port 80, where the certificate authority checks that the name is yours. Needed with `EGGMAIL_ACME_EMAIL` unless `CLOUDFLARE_API_TOKEN` is set. Nothing but that check is answered there |
| `compose.unbound.yaml` | A resolver of its own that validates DNSSEC, so DANE works |

### Ports

| Published | Container | For |
|---|---|---|
| 587, 2525 | 5587, 2525 | Sending with a password, STARTTLS. 2525 is for networks that block 587 |
| 465 | 4465 | The same with TLS from the first byte |
| 8443 | 8443 | Dashboard, webmail and API over HTTPS |
| 127.0.0.1:8080 | 8080 | Plain HTTP for health checks and the first setup, from the Docker host only |
| 25 | 2526 | Incoming mail (`compose.mailboxes.yaml`). Also publish it to receive bounces for `Delivery__BounceDomain` |
| 993 | 4993 | Mail apps over IMAP (`compose.mailboxes.yaml`) |
| 80 | 80 | Certificate checks (`compose.acme-http.yaml`) |

Check that EggMail sees the address of the sender on port 25 and not the one of Docker: [Inbound mail](../docs/operations.md#inbound-mail)
says how.

### Things worth knowing

- **The administrator password as a file.** Safer than a variable that shows in `docker inspect`. In a file of your own:

  ```yaml
  services:
    eggmail:
      environment:
        EGGMAIL_ADMIN_PASSWORD: ""
        EGGMAIL_ADMIN_PASSWORD_FILE: /run/secrets/eggmail_admin_password
      secrets: [eggmail_admin_password]
  secrets:
    eggmail_admin_password:
      file: ./secrets/admin_password.txt
  ```

  The file must be readable by user 1654, because Compose ignores `uid` and `mode` for such files: `chmod 644` the file and `chmod 700` the
  directory, and keep it out of version control.
- **The data volume** holds the SQLite files, their backups and quarantined files. Keep it on a local disk, never on network storage. With
  PostgreSQL the mail and the history are in the volume `pgdata` instead.
- **Durability.** SQLite survives a killed process by default, not a power cut. `Sqlite__SyncMode: Normal` changes that and costs speed.
- **One database role.** `compose.postgres.yaml` uses a single role for the schema and the daily work, and the dashboard says so. For
  production use a managed PostgreSQL with two roles, `Storage__Postgres__OwnerConnectionString` and
  `Storage__Postgres__RuntimeConnectionString`, and remove the `postgres` service. Several EggMail containers may share one PostgreSQL.
- **Migrations by hand.** With `Mail__Database__Migrate: Never` the server does not change the schema; run `mta migrate-db` before an update.
- **The health check** calls `/app/mta` by its full path, because the image has no shell and `/app` is not on its `PATH`.
- **Stopping** takes up to a minute: running deliveries are given time to finish.
- **Versions.** PostgreSQL, rspamd, Valkey, ClamAV and Unbound are pinned to exact versions. Raise them yourself from time to time: all five publish
  security fixes. Unbound is pinned by digest too; change the tag and the digest together.

### The DNSSEC resolver

DANE lets a receiving domain say in DNS which certificate its mail server has. EggMail trusts such a record only when the resolver has
validated it, and believes the resolver only when `Dns__TrustAuthenticatedData` is true. That is safe with a resolver on the same machine
and nowhere else: do not point it at a public one. Without it mail is still delivered, and MTA-STS and opportunistic TLS keep working.

Unbound publishes no port. Every container in the same Compose network can use it, so attach nothing there that you do not trust. EggMail needs its
address as a number, so the file gives the network the fixed range `172.30.53.0/24`. Change it, and the two addresses in the file, when
you use that range already.

## Kubernetes

| Directory | What it is |
|---|---|
| `kubernetes/base` | Services, network policy and settings, shared by the others. Not applied on its own |
| `kubernetes/sqlite` | A StatefulSet with one replica and one volume |
| `kubernetes/postgres` | A Deployment for a PostgreSQL that you already run. Raise `replicas` for availability |
| `kubernetes/k3s` | The whole mail service, with its database ([below](#k3s-the-whole-mail-service)) |
| `kubernetes/components/*` | Parts to add: `mailboxes`, `rspamd`, `clamav`, `object-storage`, `unbound` |

```sh
kubectl create namespace eggmail
kubectl -n eggmail create secret generic eggmail-admin --from-literal=admin-password='<at least 10 characters>'
kubectl apply -n eggmail -k deploy/kubernetes/sqlite
```

`kubernetes/postgres` needs the connection strings as well:

```sh
kubectl -n eggmail create secret generic eggmail-postgres \
  --from-literal=owner-connection-string='Host=pg.example;Database=eggmail;Username=eggmail_owner;Password=...;SSL Mode=Require' \
  --from-literal=runtime-connection-string='Host=pg.example;Database=eggmail;Username=eggmail_app;Password=...;SSL Mode=Require'
```

Do not edit these directories. Make an overlay of your own that names the host, the image and the parts you want:

```yaml
apiVersion: kustomize.config.k8s.io/v1beta1
kind: Kustomization
resources:
  - ../eggmail/deploy/kubernetes/postgres
components:
  - ../eggmail/deploy/kubernetes/components/mailboxes
configMapGenerator:
  - name: eggmail-config
    behavior: merge
    options: { disableNameSuffixHash: true }
    literals:
      - EGGMAIL_HOSTNAME=mail.example.com
images:
  - name: ghcr.io/eggspot/eggmail
    newTag: "1.4"
```

Any setting of the operations guide can be a line under `literals`. Pods read them only when they start:
`kubectl -n eggmail rollout restart` the workload after a change. Once the image is pinned to a version, `imagePullPolicy: IfNotPresent` is the
better choice.

**What each part needs**

| Part | Secret to create first | Notes |
|---|---|---|
| `mailboxes` | none | Adds ports 25 and 993 to the Service `eggmail-smtp`, and lets EggMail reach other IMAP servers (143, 993) to import mail |
| `rspamd` | `eggmail-spam-filter` with `password` | rspamd and Valkey in the namespace. Only EggMail can reach rspamd, and only rspamd can reach Valkey |
| `clamav` | none | ClamAV with its signatures on a volume of 2 GiB; 1.5 to 3 GB of memory. Only EggMail can reach it |
| `object-storage` | `eggmail-object-storage` with `access-key-id` and `secret-access-key` | Set `ObjectStorage__Endpoint` and `ObjectStorage__Bucket` in your overlay. The disk cache is 128 MiB, because `/data` of the PostgreSQL variant is a small temporary volume. A storage service inside the cluster needs a network policy of its own |
| `unbound` | none | A validating resolver in the pod of EggMail, see [the DNSSEC resolver](#the-dnssec-resolver). It starts as root to bind port 53, with three capabilities and nothing more, and then changes to its own user |

**Things worth knowing**

- **SQLite means one replica.** One process writes the files, on a volume that belongs to one node. The StatefulSet stops the old pod before it starts the new one, and
  keeps the volume when it is deleted. Prefer a storage class on a local SSD, never network file storage.
- **With PostgreSQL** the pod keeps nothing that has to survive: `/data` is temporary. Read
  [Running more than one replica](../docs/operations.md#running-more-than-one-replica) before raising `replicas`. The network policy lets EggMail reach pods
  labelled `app.kubernetes.io/name: postgres` in the same namespace; for a database elsewhere add a policy with its address range.
- **Services.** `eggmail` is the dashboard, the webmail and the API inside the cluster: put an Ingress in front of it. `eggmail-smtp` is a load balancer for the
  mail ports. It uses `externalTrafficPolicy: Local` so that EggMail sees the address of each client: it counts connections and failed sign-ins per address. Many
  clouds do not offer port 25 on a load balancer; ask before you plan on receiving mail.
- **Network policies** work only when the network plugin of the cluster enforces them. The base policy lets mail and HTTPS in from everywhere, and plain HTTP
  (8080) from the namespace only: an Ingress controller in another namespace needs a rule, as in `k3s/networkpolicy.yaml`. Going out it allows DNS, mail (25, 465, 587, 2525) and HTTPS, but no
  private or link-local address, so a relay or a collector inside your network needs a rule too. It covers IPv4; add the same for `::/0` on an IPv6 cluster.
- **Probes.** `/healthz` decides about restarts and `/readyz` about traffic. While the database is away the pod leaves the Service and SMTP answers `451`; it is not restarted.
- **Volumes** belong to root when they are new, so `fsGroup: 1654` hands them to the user of the image.

## k3s: the whole mail service

`kubernetes/k3s` is a complete installation for a small k3s cluster: two EggMail replicas, PostgreSQL with a daily backup, mailboxes, rspamd, object storage,
the dashboard and the webmail behind the Traefik that comes with k3s, and a port for a platform that manages EggMail with an
[admin key](../docs/operations.md#admin-keys-for-a-platform).

1. **Ask for the ports and the name.** Port 25 has to be open in both directions, and the address you send from needs a reverse DNS record with the name of the
   server. Both are settings of your provider.
2. **Make an overlay** as above with `../eggmail/deploy/kubernetes/k3s` as its resource. Set `EGGMAIL_HOSTNAME`, `EGGMAIL_ACME_EMAIL`, `Dashboard__PublicUrl`,
   `ObjectStorage__Endpoint` and `ObjectStorage__Bucket`, and patch the host name in the Ingress `eggmail`.
3. **Create the secrets.**

   ```sh
   kubectl create namespace eggmail
   owner=$(openssl rand -hex 24); runtime=$(openssl rand -hex 24)
   kubectl -n eggmail create secret generic eggmail-postgres \
     --from-literal=owner-password="$owner" --from-literal=runtime-password="$runtime" \
     --from-literal=owner-connection-string="Host=postgres;Database=eggmail;Username=eggmail_owner;Password=$owner" \
     --from-literal=runtime-connection-string="Host=postgres;Database=eggmail;Username=eggmail_app;Password=$runtime"
   kubectl -n eggmail create secret generic eggmail-admin --from-literal=admin-password='<at least 10 characters>'
   kubectl -n eggmail create secret generic eggmail-key-ring --from-literal=key="$(openssl rand -base64 32)"
   kubectl -n eggmail create secret generic eggmail-spam-filter --from-literal=password="$(openssl rand -hex 24)"
   kubectl -n eggmail create secret generic eggmail-cloudflare --from-literal=api-token='<token that may edit the DNS zone>'
   kubectl -n eggmail create secret generic eggmail-object-storage \
     --from-literal=access-key-id='...' --from-literal=secret-access-key='...'
   ```

   **Keep a copy of `eggmail-key-ring` outside the cluster.** Without it nobody can open the keys in the database, and with them the mail in object storage.
4. **Provide the certificate of the web address** as the TLS secret `eggmail-web-tls`, for example with cert-manager. The mail ports do not go through Traefik:
   EggMail orders their certificate itself, through DNS, with the Cloudflare token.
5. **Let Traefik see the visitors.** By default k3s hides their addresses. Put this into the cluster once:

   ```yaml
   apiVersion: helm.cattle.io/v1
   kind: HelmChartConfig
   metadata: { name: traefik, namespace: kube-system }
   spec:
     valuesContent: |-
       service:
         spec:
           externalTrafficPolicy: Local
   ```

   `Dashboard__TrustedProxies__0` is the pod network of k3s, `10.42.0.0/16`. Change it when your cluster uses another one.
6. **Apply your overlay** and wait for `kubectl -n eggmail rollout status deployment/eggmail`.

- **Which node answers.** The load balancer of k3s opens the mail ports on every node, but with `externalTrafficPolicy: Local` only nodes that run an EggMail pod answer. Point the
  DNS records at those nodes, or label them `svccontroller.k3s.cattle.io/enablelb=true` so only they open the ports.
- **Admin keys** work only on the Service `eggmail-admin-keys` (port 8081), and only from namespaces you allow:
  `kubectl label namespace <platform> eggmail-admin-keys=allowed`.
- **Backups.** Every night at 02:17 UTC a job writes a dump of the database to the volume `postgres-backups` and deletes those older than 14 days. The volume is on the
  same cluster as the database, so copy the dumps to a bucket as well, best with another provider and a key that cannot delete. From any job or pod that mounts the
  volume read-only: `rclone copy /backups backups:<bucket>/eggmail --max-age 25h --include "*.dump"`. The dump holds people's mail and the wrapped keys: use a private bucket.
  Restore with `pg_restore --clean --if-exists` while EggMail is scaled to zero. With object storage on, the bodies of the mail are not in the dump but in the mail
  bucket, where they stay for `Mail:ObjectDeleteDelayDays` (14) after they are deleted: a dump of the last 14 days finds all of them, an older one does not.
  Raise that setting before you keep dumps for longer. It does not protect against losing the mail bucket itself; for that, copy it too.
- **The two database roles** are made when the database volume is new. To change a password later, change it with `ALTER ROLE` and in the secret.
- **Leaving parts out.** Use `kubernetes/postgres` with the components you want when you have a managed database, or no use for object storage.
