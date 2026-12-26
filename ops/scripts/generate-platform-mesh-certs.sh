#!/bin/sh
# Provision the local platform mesh. Recheck forwarding identities on each invocation.
# POSIX sh, alpine/openssl 3. Do not call from service entrypoints.
set -eu

CERTS="${CERTS:-/certs}"
mkdir -p "$CERTS"
CERTS=$(cd "$CERTS" && pwd -P)
umask 077

refuse() {
  echo "Mesh PKI: $1" >&2
  exit 1
}

check_pair() {
  for file in "$1.key" "$1.crt"; do
    if [ -L "$file" ] || { [ -e "$file" ] && [ ! -f "$file" ]; }; then
      refuse "unexpected output path"
    fi
  done
  if [ -f "$1.crt" ] || [ -f "$1.key" ]; then
    [ -f "$1.crt" ] && [ -f "$1.key" ] || refuse "incomplete pair; no overwrite"
  fi
}

# The default development mesh directory is shared. Only an explicit,
# separate Hive mount may receive the verified-address client key.
if [ -n "${HIVE_VERIFIED_ADDRESS_DIR:-}" ]; then
  [ ! -L "$HIVE_VERIFIED_ADDRESS_DIR" ] || refuse "linked Hive output"
  HIVE_VERIFIED_ADDRESS_DIR=$(cd "$HIVE_VERIFIED_ADDRESS_DIR" && pwd -P)
  case "$HIVE_VERIFIED_ADDRESS_DIR/" in "$CERTS/"*|//) refuse "shared Hive output";; esac
  case "$CERTS/" in "$HIVE_VERIFIED_ADDRESS_DIR/"*) refuse "overlapping Hive output";; esac
fi

check_pair "$CERTS/ca"
if [ ! -f "$CERTS/ca.crt" ]; then
  openssl genrsa -out "$CERTS/ca.key" 2048
  openssl req -new -x509 -days 3650 \
    -key "$CERTS/ca.key" \
    -out "$CERTS/ca.crt" \
    -subj "/CN=aiforall-platform-mesh-ca"
fi
chmod 600 "$CERTS/ca.key"
chmod 644 "$CERTS/ca.crt"
openssl x509 -in "$CERTS/ca.crt" -noout -checkend 3600 >/dev/null || refuse "mesh authority expiring or invalid"

leaf_ok() {
  crt="$1"
  extra_sans="$2"
  text=$(openssl x509 -in "$crt" -noout -text 2>/dev/null || true)
  printf '%s' "$text" | grep -q "TLS Web Server Authentication" || return 1
  printf '%s' "$text" | grep -q "TLS Web Client Authentication" || return 1
  if [ -n "$extra_sans" ]; then
    dns=${extra_sans#DNS:}
    printf '%s' "$text" | grep -q "DNS:${dns}" || return 1
  fi
  return 0
}

issue_leaf() {
  name="$1"
  extra_sans="${2:-}"
  crt="$CERTS/${name}.crt"
  key="$CERTS/${name}.key"
  if [ -f "$crt" ] || [ -f "$key" ]; then
    check_pair "$CERTS/${name}"
    existing_san=$(extension_value "$crt" subjectAltName 2>/dev/null || true)
    if printf ',%s,' "$existing_san" | grep -qiE ',DNS:(envoy-mesh|envoy-mesh\.aiforall-local-full\.svc\.cluster\.local|hive-address|iam-service|hive-service|telegraph-service|manifesto-service|ext-authz|web),'; then
      refuse "reserved workload SAN in ${name}"
    fi
  fi
  if [ -f "$crt" ] && [ -f "$key" ] && leaf_ok "$crt" "$extra_sans"; then
    chmod 644 "$crt" "$key"
    return 0
  fi
  rm -f "$crt" "$key"
  csr="$CERTS/${name}.csr"
  ext="$CERTS/${name}.ext"
  openssl genrsa -out "$key" 2048
  openssl req -new -key "$key" -out "$csr" -subj "/CN=${name}"
  san="DNS:${name},DNS:localhost,IP:127.0.0.1"
  if [ -n "$extra_sans" ]; then
    san="${san},${extra_sans}"
  fi
  cat > "$ext" <<EOF
basicConstraints=CA:FALSE
subjectAltName=${san}
keyUsage=digitalSignature,keyEncipherment
extendedKeyUsage=serverAuth,clientAuth
EOF
  openssl x509 -req -in "$csr" -CA "$CERTS/ca.crt" -CAkey "$CERTS/ca.key" \
    -CAcreateserial -out "$crt" -days 825 -extfile "$ext"
  chmod 644 "$crt" "$key"
  rm -f "$csr" "$ext"
}

extension_value() {
  value=$(openssl x509 -in "$1" -noout -ext "$2") || return 1
  printf '%s\n' "$value" | sed '1d; s/^[[:space:]]*//; s/, /,/g; s/IP Address:/IP:/g'
}

validate_workload() {
  cert=$1
  openssl pkey -in "$key" -check -noout >/dev/null
  public=$(openssl pkey -in "$key" -pubout)
  presented=$(openssl x509 -in "$cert" -noout -pubkey)
  [ -n "$public" ] && [ "$public" = "$presented" ] || refuse "workload key mismatch"
  [ "$(extension_value "$cert" subjectAltName)" = "$san" ] || refuse "unexpected workload SAN"
  [ "$(extension_value "$cert" extendedKeyUsage)" = "$eku" ] || refuse "unexpected workload purpose"

  dates=$(openssl x509 -in "$cert" -noout -dateopt iso_8601 -dates)
  start=$(printf '%s\n' "$dates" | sed -n 's/^notBefore=\(.*\)Z$/\1/p')
  end=$(printf '%s\n' "$dates" | sed -n 's/^notAfter=\(.*\)Z$/\1/p')
  [ -n "$start" ] && [ -n "$end" ] || refuse "missing workload dates"
  before=$(date -u -d "$start" +%s)
  after=$(date -u -d "$end" +%s)
  now=$(date -u +%s)
  duration=$((after - before))
  [ "$before" -le "$now" ] && [ "$duration" -gt 0 ] || refuse "invalid workload dates"
  renew_at=$((before + duration / 2))
  # Authenticate expired material only to establish ownership for renewal.
  # The caller never reuses or publishes it after the half-life boundary.
  at=$now
  if [ "$now" -ge "$after" ]; then at=$before; fi
  set -- -CAfile "$CERTS/ca.crt" -no-CApath -no-CAstore -attime "$at" -verify_hostname "$name"
  openssl verify "$@" -purpose sslclient "$cert" >/dev/null
  case "$usage" in
    *serverAuth*) openssl verify "$@" -purpose sslserver "$cert" >/dev/null ;;
  esac
}

issue_workload() (
  name=$1
  out_dir=$2
  extra_sans=${3:-}
  base="$out_dir/$name"
  san="DNS:$name"
  usage=clientAuth
  eku="TLS Web Client Authentication"
  group=1000
  if [ "$name" != hive-address ]; then
    san="$san,DNS:localhost,IP:127.0.0.1"
    if [ -n "$extra_sans" ]; then
      san="$san,$extra_sans"
    fi
    usage="serverAuth,$usage"
    eku="TLS Web Server Authentication,$eku"
  fi
  if [ "$name" = envoy-mesh ]; then
    group=101
  elif [ "$name" = ext-authz ]; then
    group=65534
  fi

  # One writer per pair. Work on the same filesystem so a checked renewal
  # replaces only the certificate, never the existing key or the authority.
  stage="$out_dir/.$name.issuer"
  mkdir "$stage" || refuse "workload issuer already reserved"
  trap 'rm -f "$stage"/*; rmdir "$stage"' EXIT
  check_pair "$base"
  key="$base.key"
  if [ -f "$key" ]; then
    validate_workload "$base.crt"
  else
    key="$stage/leaf.key"
    openssl genrsa -out "$key" 2048
  fi
  if [ "$(id -u)" = 0 ]; then
    chown "root:$group" "$key"
    chmod 0440 "$key"
  else
    chmod 0600 "$key"
  fi
  if [ -f "$base.crt" ] && [ "$duration" -le 3600 ] && [ "$now" -lt "$renew_at" ]; then
    exit 0
  fi

  # OpenSSL 3.0 x509 -days cannot express a one-hour interval.
  openssl req -new -key "$key" -out "$stage/leaf.csr" -subj "/CN=$name"
  issued=$(date -u +%s)
  not_before=$(date -u -d "@$issued" +%Y%m%d%H%M%SZ)
  not_after=$(date -u -d "@$((issued + 3600))" +%Y%m%d%H%M%SZ)
  (
    cd "$stage"
    : > index
    cat > issuer.cnf <<EOF
[ca]
default_ca = issuer
[issuer]
database = index
new_certs_dir = .
rand_serial = yes
default_md = sha256
policy = subject
[subject]
commonName = supplied
EOF
    cat > leaf.ext <<EOF
basicConstraints=critical,CA:FALSE
subjectAltName=$san
keyUsage=critical,digitalSignature,keyEncipherment
extendedKeyUsage=$usage
EOF
    openssl ca -batch -notext -rand_serial -config issuer.cnf \
      -cert "$CERTS/ca.crt" -keyfile "$CERTS/ca.key" -startdate "$not_before" -enddate "$not_after" \
      -in leaf.csr -extfile leaf.ext -out leaf.crt
  )
  validate_workload "$stage/leaf.crt"
  [ "$before" -eq "$issued" ] && [ "$duration" -eq 3600 ] && [ "$now" -lt "$renew_at" ] ||
    refuse "invalid issued workload lifetime"
  chmod 644 "$stage/leaf.crt"
  if [ "$key" != "$base.key" ]; then mv "$key" "$base.key"; fi
  mv "$stage/leaf.crt" "$base.crt"
)

issue_workload "iam-service" "$CERTS" "DNS:iam.aiforall-platform.svc.cluster.local"
issue_workload "hive-service" "$CERTS" "DNS:hive.aiforall-platform.svc.cluster.local"
issue_workload "telegraph-service" "$CERTS" "DNS:telegraph.aiforall-platform.svc.cluster.local"
issue_workload "manifesto-service" "$CERTS" "DNS:manifesto.aiforall-platform.svc.cluster.local"
issue_leaf "oauth-connect-service"
issue_workload "envoy-mesh" "$CERTS"
if [ -n "${HIVE_VERIFIED_ADDRESS_DIR:-}" ]; then
  issue_workload "hive-address" "$HIVE_VERIFIED_ADDRESS_DIR"
fi
issue_workload "ext-authz" "$CERTS" "DNS:ext-authz.aiforall-gateway.svc.cluster.local"
issue_workload "web" "$CERTS" "DNS:web.aiforall-gateway.svc.cluster.local"
issue_leaf "mesh-client"

# Stage per-workload read-only directories containing only ca.crt and that
# workload's own leaf pair (never ca.key or another workload's private key).
stage_workload_dir() {
  wname=$1
  wdir="$CERTS/workloads/$wname"
  mkdir -p "$wdir"
  cp "$CERTS/ca.crt" "$wdir/ca.crt"
  cp "$CERTS/$wname.crt" "$wdir/$wname.crt"
  cp "$CERTS/$wname.key" "$wdir/$wname.key"
  chmod 644 "$wdir/ca.crt" "$wdir/$wname.crt"
  chmod 640 "$wdir/$wname.key"
}

for svc_leaf in iam-service hive-service telegraph-service manifesto-service oauth-connect-service ext-authz web envoy-mesh; do
  stage_workload_dir "$svc_leaf"
done

# This volume is separate from the platform mesh directory, which other
# services also mount. Only the IAM and Telegraph runtime group can read it.
if [ -n "${RESET_DELIVERY_CAPABILITY_DIR:-}" ]; then
  capability="$RESET_DELIVERY_CAPABILITY_DIR/capability"
  if [ ! -f "$capability" ]; then
    temporary=$(mktemp "$RESET_DELIVERY_CAPABILITY_DIR/.capability.XXXXXX")
    trap 'rm -f "$temporary"' EXIT
    openssl rand -hex 32 > "$temporary"
    chown root:1000 "$temporary"
    chmod 0440 "$temporary"
    if ! ln "$temporary" "$capability" && [ ! -f "$capability" ]; then
      exit 1
    fi
  fi
fi
