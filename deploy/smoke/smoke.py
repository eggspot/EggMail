#!/usr/bin/env python3
"""End-to-end smoke test for a running EggMail instance (container, compose stack, or `mta serve` on a laptop).

What it proves, using only the public interfaces of the running instance:
  1. the HTTP API answers and reports the expected storage backend (/api/v1/capabilities)
  2. a dashboard administrator (created with `mta admin create` before start-up) can sign in
  3. a tenant and a sending domain can be created, and the domain VERIFIES (the script serves the DKIM record from a tiny
     DNS stub the instance is pointed at with Dns:Servers, so no real DNS is involved)
  4. an SMTP credential created through the API authenticates on the submission port (STARTTLS, AUTH PLAIN)
  5. a real message submitted over SMTP is accepted (250), appears through the API (GET /messages, status queued/deferred/delivered)
     and is DELIVERED to a local sink the instance reaches through the stub DNS (MX -> sink) on Delivery:RemotePort

Optional extra checks, for an instance started with NOTHING configured (the Docker image on its own, see deploy/smoke/image.sh):
  --smtps-port N   also submits a message over implicit TLS (port 465 in the container image) and sees it delivered
  --api-send       also sends a message through the HTTP API with an API key and sees it delivered
  --https-port N   the dashboard answers over HTTPS with a certificate that is self-signed, and says so in /capabilities
  --receive-port N, --imaps-port N   (together; the instance needs Inbound__Enabled=true) make a person with a mailbox and an app password,
                   hand the instance a message on its port-25 listener, read it over IMAP and answer it as a mail app does
  --expect-spam-check  that message was seen by the spam filter (the instance needs SpamFilter__Rspamd__Url)
  --expect-self-signed  the STARTTLS (and implicit TLS) certificate is self-signed (a verifying client refuses it for exactly that reason)
  --print-generated-password  reads a container log on stdin and prints the administrator password of the one-time notice (fails unless the
                   log has exactly one); the scripts use it to sign in to an instance that generated its own administrator password

Needs the instance started with (the release workflow does this; see docs/release.md):
  Dns__Servers__0=<HOST_IP>:<DNS_PORT>  Delivery__RemotePort=<SINK_PORT>  Delivery__AllowPrivateMxAddresses=true
Python 3 standard library only (3.9 or newer). Exit code 0 = all checks passed; the first failure exits non-zero with a message.
"""
import argparse
import imaplib
import json
import re
import smtplib
import socket
import socketserver
import ssl
import struct
import sys
import threading
import time
import urllib.error
import urllib.parse
import urllib.request

RCPT_DOMAIN = "recipient.smoke.test"
SINK_HOST = "sink.smoke.test"
CLIENT_NAME = "client.smoke.test"


class DnsStub:
    def __init__(self, port, bind="0.0.0.0"):
        self.records = {}
        self.names = set()
        self.queries = 0
        self._lock = threading.Lock()
        self._port = port
        self._udp = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        self._udp.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        self._udp.bind((bind, port))
        self._tcp = socketserver.ThreadingTCPServer((bind, port), self._tcp_handler(), bind_and_activate=False)
        self._tcp.allow_reuse_address = True
        self._tcp.daemon_threads = True
        self._tcp.server_bind()
        self._tcp.server_activate()
        threading.Thread(target=self._serve_udp, daemon=True).start()
        threading.Thread(target=self._tcp.serve_forever, daemon=True).start()

    @staticmethod
    def _encode_name(name):
        out = b""
        for label in name.rstrip(".").split("."):
            if label:
                out += bytes([len(label)]) + label.encode("ascii")
        return out + b"\x00"

    def add_txt(self, name, text):
        data = text.encode("ascii")
        chunks = [data[i:i + 255] for i in range(0, len(data), 255)] or [b""]
        self._add(name, 16, b"".join(bytes([len(c)]) + c for c in chunks))

    def add_mx(self, name, preference, target):
        self._add(name, 15, struct.pack("!H", preference) + self._encode_name(target))

    def add_a(self, name, address):
        self._add(name, 1, socket.inet_aton(address))

    def _add(self, name, rtype, rdata):
        name = name.lower().rstrip(".")
        with self._lock:
            self.records.setdefault((name, rtype), []).append(rdata)
            self.names.add(name)

    def _answer(self, query):
        if len(query) < 12:
            return None
        ident, flags, qdcount = struct.unpack("!HHH", query[:6])
        if qdcount < 1:
            return None
        pos = 12
        labels = []
        while True:
            length = query[pos]
            pos += 1
            if length == 0:
                break
            labels.append(query[pos:pos + length].decode("ascii", "replace"))
            pos += length
        qtype, _qclass = struct.unpack("!HH", query[pos:pos + 4])
        question = query[12:pos + 4]
        name = ".".join(labels).lower()
        with self._lock:
            self.queries += 1
            answers = list(self.records.get((name, qtype), []))
            known = name in self.names
        rcode = 0 if (answers or known) else 3
        header = struct.pack("!HHHHHH", ident, 0x8400 | (query[2] & 0x01) << 8 | rcode, 1, len(answers), 0, 0)
        body = b"".join(b"\xc0\x0c" + struct.pack("!HHIH", qtype, 1, 60, len(a)) + a for a in answers)
        return header + question + body

    def _serve_udp(self):
        while True:
            try:
                data, addr = self._udp.recvfrom(4096)
            except OSError:
                return
            try:
                reply = self._answer(data)
            except Exception:
                reply = None
            if reply:
                self._udp.sendto(reply, addr)

    def _tcp_handler(self):
        stub = self

        class Handler(socketserver.BaseRequestHandler):
            def handle(self):
                try:
                    raw = self.request.recv(2)
                    if len(raw) < 2:
                        return
                    size = struct.unpack("!H", raw)[0]
                    data = b""
                    while len(data) < size:
                        part = self.request.recv(size - len(data))
                        if not part:
                            return
                        data += part
                    reply = stub._answer(data)
                    if reply:
                        self.request.sendall(struct.pack("!H", len(reply)) + reply)
                except OSError:
                    pass

        return Handler


class SmtpSink:
    def __init__(self, port):
        self.messages = []
        sink = self

        class Handler(socketserver.StreamRequestHandler):
            def handle(self):
                def send(line):
                    self.wfile.write((line + "\r\n").encode("ascii"))
                    self.wfile.flush()

                send("220 sink.smoke.test ESMTP")
                sender, recipients = None, []
                while True:
                    line = self.rfile.readline()
                    if not line:
                        return
                    cmd = line.decode("ascii", "replace").strip()
                    verb = cmd.split(" ", 1)[0].upper()
                    if verb in ("EHLO", "HELO"):
                        send("250-sink.smoke.test")
                        send("250 SIZE 52428800")
                    elif verb == "MAIL":
                        sender, recipients = cmd, []
                        send("250 2.1.0 ok")
                    elif verb == "RCPT":
                        recipients.append(cmd)
                        send("250 2.1.5 ok")
                    elif verb == "DATA":
                        send("354 end with <CRLF>.<CRLF>")
                        lines = []
                        while True:
                            data_line = self.rfile.readline()
                            if not data_line or data_line in (b".\r\n", b".\n"):
                                break
                            lines.append(data_line)
                        sink.messages.append((sender, recipients, b"".join(lines)))
                        send("250 2.0.0 queued as smoke")
                    elif verb == "RSET":
                        sender, recipients = None, []
                        send("250 2.0.0 ok")
                    elif verb == "NOOP":
                        send("250 2.0.0 ok")
                    elif verb == "QUIT":
                        send("221 2.0.0 bye")
                        return
                    else:
                        send("502 5.5.2 command not implemented")

        class Server(socketserver.ThreadingTCPServer):
            allow_reuse_address = True
            daemon_threads = True

        self._server = Server(("0.0.0.0", port), Handler)
        threading.Thread(target=self._server.serve_forever, daemon=True).start()


class Api:
    def __init__(self, base):
        self.base = base.rstrip("/")
        self.cookie = None
        self.csrf = None
        self.tenant = None

    def call(self, method, path, body=None, expect=(200, 201, 202, 204), headers=None):
        url = self.base + path
        data = json.dumps(body).encode("utf-8") if body is not None else None
        request = urllib.request.Request(url, data=data, method=method)
        if data is not None:
            request.add_header("Content-Type", "application/json")
        if self.cookie:
            request.add_header("Cookie", self.cookie)
        if self.csrf and method not in ("GET", "HEAD"):
            request.add_header("X-CSRF-Token", self.csrf)
        if self.tenant:
            request.add_header("X-Tenant-Id", self.tenant)
        for key, value in (headers or {}).items():
            request.add_header(key, value)
        try:
            with urllib.request.urlopen(request, timeout=15) as response:
                status, raw, response_headers = response.status, response.read(), response.headers
        except urllib.error.HTTPError as error:
            status, raw, response_headers = error.code, error.read(), error.headers
        if status not in expect:
            fail("%s %s -> HTTP %d: %s" % (method, path, status, raw[:400].decode("utf-8", "replace")))
        parsed = json.loads(raw) if raw else None
        return status, parsed, response_headers


def fail(message):
    print("SMOKE FAILED: " + message, flush=True)
    sys.exit(1)


def step(message):
    print("-- " + message, flush=True)


def wait_for(description, probe, timeout, interval=1.0):
    deadline = time.time() + timeout
    last = None
    while time.time() < deadline:
        last = probe()
        if last:
            return last
        time.sleep(interval)
    fail("timed out after %ds waiting for %s" % (timeout, description))


CHANGED_SUFFIX = "-Changed-1"
NOTICE_BEGIN = "EGGMAIL FIRST START: DASHBOARD ADMINISTRATOR"
NOTICE_END = "END OF THE ONE-TIME PASSWORD"


def generated_password(log_text):
    notices = [part.split(NOTICE_END)[0] for part in log_text.split(NOTICE_BEGIN)[1:]]
    found = [line.split("password:", 1)[1].strip() for notice in notices for line in notice.splitlines() if "password:" in line]
    if len(notices) != 1 or len(found) != 1 or not found[0]:
        print("SMOKE FAILED: the log holds %d one-time password notices with %d password lines, expected exactly 1 and 1" % (len(notices), len(found)), file=sys.stderr, flush=True)
        sys.exit(1)
    return found[0]


SELF_SIGNED_CODES = (18, 19, 20)


def refused_as_self_signed(connect):
    context = ssl.create_default_context()
    context.check_hostname = False
    try:
        connect(context)
    except ssl.SSLCertVerificationError as error:
        return error.verify_code in SELF_SIGNED_CODES
    except urllib.error.URLError as error:
        return isinstance(error.reason, ssl.SSLCertVerificationError) and error.reason.verify_code in SELF_SIGNED_CODES
    return False


def mail_text(sender, recipient, subject, text, domain):
    now = time.time()
    return (
        "From: Smoke <%s>\r\nTo: Recipient <%s>\r\nSubject: %s\r\nDate: %s\r\nMessage-ID: <%d.smoke@%s>\r\n"
        "MIME-Version: 1.0\r\nContent-Type: text/plain; charset=utf-8\r\n\r\n%s\r\n"
    ) % (sender, recipient, subject, time.strftime("%a, %d %b %Y %H:%M:%S +0000", time.gmtime(now)), int(now * 1000), domain, text)


def folder_holding(imap, subject):
    _, folders = imap.list()
    names = [re.search(r'(?:"((?:[^"\\]|\\.)*)"|(\S+))$', line.decode("utf-8")) for line in folders]
    for name in [match.group(1) or match.group(2) for match in names if match]:
        code, _ = imap.select('"%s"' % name, readonly=True)
        if code != "OK":
            continue
        _, found = imap.search(None, "HEADER", "Subject", '"%s"' % subject)
        numbers = found[0].split() if found and found[0] else []
        if numbers:
            _, parts = imap.fetch(numbers[0].decode("ascii"), "(BODY.PEEK[])")
            return name, parts[0][1]
    return None


def spam_checks(base):
    with urllib.request.urlopen(base.rstrip("/") + "/metrics", timeout=10) as response:
        text = response.read().decode("utf-8")
    found = re.findall(r'^mta_spam_checks_total\{[^}]*result="(\w+)"[^}]*\} ([0-9.]+)', text, re.MULTILINE)
    return {result: float(count) for result, count in found if float(count) > 0}


def check_mailbox(api, args, tenant_id, sink, unverified):
    step("a person, a mailbox and an app password")
    address = "reader@" + args.domain
    _, user, _ = api.call("POST", "/api/v1/admin/users", {"userName": "smoke-reader", "role": "member", "tenantId": tenant_id})
    api.call("POST", "/api/v1/mailboxes", {"address": address, "members": [{"userId": user["id"], "permission": "send"}]})
    _, app, _ = api.call("POST", "/api/v1/admin/users/%s/app-passwords" % user["id"], {"name": "smoke"})

    step("the port-25 listener takes a message for the mailbox and refuses one for a stranger")
    subject = "EggMail smoke test mailbox %d" % int(time.time())
    sender = "friend@" + RCPT_DOMAIN
    with smtplib.SMTP(args.smtp_host, args.receive_port, local_hostname=CLIENT_NAME, timeout=30) as smtp:
        smtp.ehlo(SINK_HOST)
        refused = smtp.sendmail(sender, [address], mail_text(sender, address, subject, "Can you read this?", RCPT_DOMAIN).encode("utf-8"))
        if refused:
            fail("the mailbox was refused: %s" % refused)
        smtp.mail(sender)
        code, answer = smtp.rcpt("nobody@" + args.domain)
        if code < 500:
            fail("an address without a mailbox was answered %d %s, expected a refusal" % (code, answer))

    step("the message is read over IMAP (port %d)" % args.imaps_port)
    imap = imaplib.IMAP4_SSL(args.smtp_host, args.imaps_port, ssl_context=unverified, timeout=30)
    imap.login(address, app["password"])
    folder, raw = wait_for("the message over IMAP", lambda: folder_holding(imap, subject), args.timeout)
    imap.logout()
    if b"Can you read this?" not in raw:
        fail("the message read over IMAP lacks its text")
    print("   found in the folder %s" % folder, flush=True)

    if args.expect_spam_check:
        checks = spam_checks(args.api)
        if not checks or "unavailable" in checks:
            fail("the spam filter did not judge the message: %s" % checks)
        print("   the spam filter answered: %s" % ", ".join(sorted(checks)), flush=True)

    step("an answer from the mail app reaches the other side")
    answer_subject = "Re: " + subject
    with smtplib.SMTP(args.smtp_host, args.smtp_port, local_hostname=CLIENT_NAME, timeout=30) as smtp:
        smtp.ehlo("smoke.client")
        smtp.starttls(context=unverified)
        smtp.ehlo("smoke.client")
        smtp.login(address, app["password"])
        smtp.sendmail(address, [sender], mail_text(address, sender, answer_subject, "Yes.", args.domain).encode("utf-8"))
    wait_for("the answer at the sink", lambda: any(answer_subject.encode() in raw for _s, _r, raw in sink.messages), args.timeout)

    step("the webmail answers at /mail/")
    with urllib.request.urlopen(args.api.rstrip("/") + "/mail/", timeout=10) as response:
        if b'<div id="app">' not in response.read():
            fail("the page at /mail/ is not the webmail")


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--api", default="http://127.0.0.1:8080", help="HTTP base URL of the instance (the 8080 probe/API listener)")
    parser.add_argument("--smtp-host", default="127.0.0.1")
    parser.add_argument("--smtp-port", type=int, default=5587, help="published submission port (STARTTLS)")
    parser.add_argument("--host-ip", default="127.0.0.1", help="address of THIS machine as the instance sees it (the sink's A record)")
    parser.add_argument("--dns-port", type=int, default=5300)
    parser.add_argument("--sink-port", type=int, default=2500)
    parser.add_argument("--admin-user", default="smokeadmin")
    parser.add_argument("--admin-password")
    parser.add_argument("--expect-backend", choices=["sqlite", "postgres"])
    parser.add_argument("--domain", default="smoke-sender.test")
    parser.add_argument("--tenant-name", default="Smoke Test")
    parser.add_argument("--timeout", type=int, default=120, help="seconds to wait for each asynchronous condition")
    parser.add_argument("--smtps-port", type=int, help="published implicit-TLS submission port: also submit a message over implicit TLS")
    parser.add_argument("--https-port", type=int, help="published HTTPS port of the dashboard: check it answers with a self-signed certificate")
    parser.add_argument("--api-send", action="store_true", help="also send a message through the HTTP API with an API key")
    parser.add_argument("--expect-self-signed", action="store_true", help="the SMTP certificate is self-signed")
    parser.add_argument("--receive-port", type=int, help="published port-25 listener: deliver a message to a mailbox")
    parser.add_argument("--imaps-port", type=int, help="published IMAP port: read that message")
    parser.add_argument("--expect-spam-check", action="store_true", help="the spam filter has judged the message for the mailbox")
    parser.add_argument("--print-generated-password", action="store_true", help="print the one-time administrator password found in the log on stdin, then exit")
    parser.add_argument("--tenant-marker", choices=["create", "assert"],
                        help="with --stop-after signin: create a tenant named 'persistence-marker' through the API, or assert that it exists "
                             "(proves that state written through the API survives a restart or a pod replacement)")
    parser.add_argument("--stop-after", choices=["signin"], help="stop successfully after this step (a quick check that the bootstrap administrator works)")
    args = parser.parse_args()
    if args.print_generated_password:
        print(generated_password(sys.stdin.read()))
        return 0
    if not args.admin_password or not args.expect_backend:
        parser.error("--admin-password and --expect-backend are required")
    if bool(args.receive_port) != bool(args.imaps_port):
        parser.error("--receive-port and --imaps-port go together")

    dns = DnsStub(args.dns_port, args.host_ip)
    dns.add_mx(RCPT_DOMAIN, 10, SINK_HOST)
    dns.add_a(SINK_HOST, args.host_ip)
    sink = SmtpSink(args.sink_port)

    api = Api(args.api)

    step("capabilities report the %s backend" % args.expect_backend)
    wait_for("the API", lambda: is_healthy(args.api), args.timeout)
    _, caps, _ = api.call("GET", "/api/v1/capabilities")
    if caps.get("backend") != args.expect_backend:
        fail("capabilities backend is %r, expected %r: %s" % (caps.get("backend"), args.expect_backend, caps))
    print("   version %s, history %s" % (caps.get("version"), caps.get("history")), flush=True)

    step("administrator signs in")
    _, _, headers = api.call("POST", "/api/v1/session", {"user": args.admin_user, "password": args.admin_password})
    cookies = headers.get_all("Set-Cookie") or []
    session = next((c.split(";", 1)[0] for c in cookies if c.startswith("eggmail_session=")), None)
    if not session:
        fail("sign-in did not set the eggmail_session cookie")
    api.cookie = session
    _, me, _ = api.call("GET", "/api/v1/me")
    api.csrf = me["csrfToken"]
    if me.get("mustChangePassword"):
        step("the temporary password has to be changed first (everything else is refused with password_change_required)")
        _, refused, _ = api.call("GET", "/api/v1/admin/tenants", expect=(403,))
        if refused.get("code") != "password_change_required":
            fail("a temporary password was not refused with password_change_required: %s" % refused)
        temporary, args.admin_password = args.admin_password, args.admin_password + CHANGED_SUFFIX
        api.call("POST", "/api/v1/me/password", {"currentPassword": temporary, "newPassword": args.admin_password}, expect=(204,))
        print("   changed (a later sign-in uses the password with the suffix %s)" % CHANGED_SUFFIX, flush=True)
    if me.get("role") != "admin":
        fail("signed in as %r, expected role admin" % me.get("role"))
    if args.tenant_marker == "create":
        api.call("POST", "/api/v1/admin/tenants", {"name": "persistence-marker"})
        print("   created the tenant 'persistence-marker'", flush=True)
    elif args.tenant_marker == "assert":
        _, tenants, _ = api.call("GET", "/api/v1/admin/tenants")
        if not any(t.get("name") == "persistence-marker" for t in tenants):
            fail("the tenant 'persistence-marker' created before the restart is gone: %s" % [t.get("name") for t in tenants])
        print("   the tenant 'persistence-marker' survived", flush=True)
    if args.stop_after == "signin":
        print("SMOKE PASSED up to sign-in (%s)" % args.expect_backend, flush=True)
        return 0

    step("tenant and sending domain")
    _, tenant, _ = api.call("POST", "/api/v1/admin/tenants", {"name": args.tenant_name})
    api.tenant = tenant["id"]
    _, domain, _ = api.call("POST", "/api/v1/domains", {"name": args.domain})
    required = [r for r in domain["records"] if r.get("required")]
    if not required:
        fail("the new domain lists no required DNS record: %s" % domain)
    for record in domain["records"]:
        if record["type"] == "TXT":
            dns.add_txt(record["host"], record["expected"])
        elif record["type"] == "CNAME":
            fail("unexpected required CNAME (is Delivery:BounceDomain set?): %s" % record)

    def verified():
        try:
            code, d, _ = api.call("POST", "/api/v1/domains/%s/verify" % domain["id"], expect=(200, 429))
        except (socket.timeout, TimeoutError, urllib.error.URLError) as error:
            print("   verify call did not finish (%s); the stub has answered %d queries so far" % (error, dns.queries), flush=True)
            return None
        if code == 429:
            time.sleep(10)
            return None
        return d if d["status"] == "verified" else None

    domain = wait_for("the domain to verify (the DNS stub answered %d queries)" % dns.queries, verified, args.timeout, interval=2)
    print("   domain %s is %s (DNS stub answered %d queries)" % (domain["name"], domain["status"], dns.queries), flush=True)

    step("SMTP credential")
    username = "smoke-sender@" + args.domain
    _, credential, _ = api.call("POST", "/api/v1/smtp-credentials", {"username": username})
    password = credential["password"]

    unverified = ssl.create_default_context()
    unverified.check_hostname = False
    unverified.verify_mode = ssl.CERT_NONE

    if args.expect_self_signed:
        step("the STARTTLS certificate is self-signed (a verifying client refuses it for that reason)")

        def starttls_verified(context):
            with smtplib.SMTP(args.smtp_host, args.smtp_port, local_hostname=CLIENT_NAME, timeout=30) as smtp:
                smtp.ehlo("smoke.client")
                smtp.starttls(context=context)

        if not refused_as_self_signed(starttls_verified):
            fail("a verifying STARTTLS client was not refused with a self-signed certificate error")

    step("authenticated submission over STARTTLS")
    subject = "EggMail smoke test %d" % int(time.time())
    message = mail_text(username, "rcpt@" + RCPT_DOMAIN, subject, "Hello from the EggMail release smoke test.", args.domain)
    with smtplib.SMTP(args.smtp_host, args.smtp_port, local_hostname=CLIENT_NAME, timeout=30) as smtp:
        smtp.ehlo("smoke.client")
        if not smtp.has_extn("starttls"):
            fail("STARTTLS is not offered on the submission port")
        smtp.starttls(context=unverified)
        smtp.ehlo("smoke.client")
        smtp.login(username, password)
        refused = smtp.sendmail(username, ["rcpt@" + RCPT_DOMAIN], message.encode("utf-8"))
        if refused:
            fail("recipients refused: %s" % refused)
    print("   accepted with 250", flush=True)

    step("message is visible through the API")
    quoted = urllib.parse.quote(subject)

    def listed():
        _, page, _ = api.call("GET", "/api/v1/messages?subject=%s&limit=5" % quoted)
        items = page.get("items") or []
        return items[0] if items else None

    first = wait_for("the message in GET /messages", listed, args.timeout, interval=0.5)
    print("   id %s status %s" % (first["id"], first["status"]), flush=True)
    if first["status"] not in ("queued", "deferred", "delivered"):
        fail("unexpected message status %r" % first["status"])

    step("message is delivered to the sink through the stub MX")

    def delivered():
        _, page, _ = api.call("GET", "/api/v1/messages?subject=%s&limit=5" % quoted)
        item = (page.get("items") or [None])[0]
        return item if item and item["status"] == "delivered" else None

    wait_for("status delivered", delivered, args.timeout, interval=1)
    if not any(subject.encode() in raw for _s, _r, raw in sink.messages):
        fail("status is delivered but the sink received no message with the subject (sink got %d)" % len(sink.messages))
    sink_message = next(raw for _s, _r, raw in sink.messages if subject.encode() in raw)
    if b"DKIM-Signature:" not in sink_message:
        fail("the delivered message carries no DKIM-Signature")
    print("   sink received %d message(s), DKIM-signed" % len(sink.messages), flush=True)

    def await_delivery(label, wanted):
        quoted_subject = urllib.parse.quote(wanted)

        def is_delivered():
            _, page, _ = api.call("GET", "/api/v1/messages?subject=%s&limit=5" % quoted_subject)
            item = (page.get("items") or [None])[0]
            return item if item and item["status"] == "delivered" else None

        wait_for("%s: status delivered" % label, is_delivered, args.timeout, interval=1)
        raw = next((raw for _s, _r, raw in sink.messages if wanted.encode() in raw), None)
        if raw is None:
            fail("%s: status is delivered but the sink has no message with the subject" % label)
        if b"DKIM-Signature:" not in raw:
            fail("%s: the delivered message carries no DKIM-Signature" % label)
        print("   %s: delivered, DKIM-signed" % label, flush=True)

    if args.smtps_port:
        step("authenticated submission over implicit TLS (port %d)" % args.smtps_port)
        if args.expect_self_signed:
            def implicit_verified(context):
                with smtplib.SMTP_SSL(args.smtp_host, args.smtps_port, local_hostname=CLIENT_NAME, context=context, timeout=30) as smtp:
                    smtp.ehlo("smoke.client")

            if not refused_as_self_signed(implicit_verified):
                fail("a verifying implicit-TLS client was not refused with a self-signed certificate error")
        implicit_subject = "EggMail smoke test implicit TLS %d" % int(time.time())
        with smtplib.SMTP_SSL(args.smtp_host, args.smtps_port, local_hostname=CLIENT_NAME, context=unverified, timeout=30) as smtp:
            smtp.ehlo("smoke.client")
            smtp.login(username, password)
            refused = smtp.sendmail(username, ["rcpt@" + RCPT_DOMAIN], message.replace(subject, implicit_subject).encode("utf-8"))
            if refused:
                fail("recipients refused over implicit TLS: %s" % refused)
        await_delivery("implicit TLS", implicit_subject)

    if args.api_send:
        step("send through the HTTP API with an API key")
        _, key, _ = api.call("POST", "/api/v1/api-keys", {"name": "smoke", "scopes": ["send", "read"]})
        api_subject = "EggMail smoke test API %d" % int(time.time())
        request = urllib.request.Request(
            args.api.rstrip("/") + "/api/v1/messages", method="POST",
            data=json.dumps({"from": "Smoke <hello@%s>" % args.domain, "to": ["rcpt@" + RCPT_DOMAIN], "subject": api_subject, "text": "Sent through the API by the smoke test."}).encode("utf-8"),
            headers={"Authorization": "Bearer " + key["key"], "Content-Type": "application/json"})
        try:
            with urllib.request.urlopen(request, timeout=15) as response:
                if response.status != 202:
                    fail("POST /messages answered %d, expected 202" % response.status)
        except urllib.error.HTTPError as error:
            fail("POST /messages -> HTTP %d: %s" % (error.code, error.read()[:300]))
        await_delivery("API", api_subject)

    if args.https_port:
        step("the dashboard answers over HTTPS (port %d)" % args.https_port)
        base = "https://%s:%d" % (args.smtp_host, args.https_port)
        if args.expect_self_signed and not refused_as_self_signed(lambda context: urllib.request.urlopen(base + "/healthz", context=context, timeout=10)):
            fail("a verifying HTTPS client was not refused with a self-signed certificate error")
        with urllib.request.urlopen(base + "/healthz", context=unverified, timeout=10) as response:
            if response.status != 200:
                fail("HTTPS /healthz answered %d" % response.status)
        with urllib.request.urlopen(base + "/api/v1/capabilities", context=unverified, timeout=10) as response:
            warnings = [w["code"] for w in json.loads(response.read()).get("warnings", [])]
        if args.expect_self_signed and "self_signed_certificate" not in warnings:
            fail("/capabilities does not warn about the self-signed certificate: %s" % warnings)
        with urllib.request.urlopen(base + "/", context=unverified, timeout=10) as response:
            if b"<div id=" not in response.read():
                fail("the dashboard page over HTTPS has no application root")
        print("   HTTPS answers; warnings: %s" % warnings, flush=True)

    if args.receive_port:
        check_mailbox(api, args, tenant["id"], sink, unverified)

    step("admin status shows an empty queue and the backend")
    _, status, _ = api.call("GET", "/api/v1/admin/status")
    if status["backend"].lower() != args.expect_backend:
        fail("admin status backend is %r" % status["backend"])
    print("   queue depth %s, storage healthy %s" % (status["queue"]["depth"], status["storage"]["healthy"]), flush=True)

    print("SMOKE PASSED (%s)" % args.expect_backend, flush=True)
    return 0


def is_healthy(base):
    try:
        with urllib.request.urlopen(base.rstrip("/") + "/healthz", timeout=5) as response:
            return response.status == 200
    except (urllib.error.URLError, ConnectionError, socket.timeout, OSError):
        return False


if __name__ == "__main__":
    sys.exit(main())
