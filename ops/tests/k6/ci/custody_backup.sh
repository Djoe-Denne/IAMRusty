#!/bin/sh
# Only in the disposable PostgreSQL 15 pod. Nothing from this volume is exported.
set -eu
umask 077
test "$K6_RESTORE_UID" = "$1"
test "$(id -un)" = postgres
unset PGHOST PGHOSTADDR PGDATABASE PGPASSWORD PGPORT
db=$2
organization=$3
root=$(mktemp -d /run/restore/verify.XXXXXXXX)
copy="$root/data"

# Return only counts and digests, never material, key references or authentication data.
inventory() {
    psql --no-password --no-psqlrc --quiet --tuples-only --no-align --set ON_ERROR_STOP=1 \
        --host "$1" --port "$2" --username postgres --dbname "$db" --set organization="$organization" <<'SQL'
WITH records AS (
    SELECT count(*) n, string_agg(to_jsonb(r)::text, chr(10) ORDER BY record_id) contents
    FROM hive_protected_records r WHERE organization_id=:'organization'::uuid
), copies AS (
    SELECT count(*) n, string_agg(to_jsonb(c)::text, chr(10) ORDER BY snapshot_id, record_id) contents
    FROM hive_protected_copies c WHERE organization_id=:'organization'::uuid
), snapshots AS (
    SELECT count(*) n, string_agg(to_jsonb(s)::text, chr(10) ORDER BY snapshot_id) contents
    FROM hive_protected_snapshots s WHERE organization_id=:'organization'::uuid AND verified_at IS NOT NULL
)
SELECT encode(sha256(convert_to(records.contents || copies.contents || snapshots.contents, 'UTF8')), 'hex')
FROM records, copies, snapshots WHERE records.n=14 AND copies.n=20 AND snapshots.n=3;
SQL
}

original=$(inventory /var/run/postgresql 5432)
test "${#original}" = 64
pg_basebackup -h /var/run/postgresql -p 5432 -U postgres --no-password -D "$copy" \
    --checkpoint=fast --wal-method=stream --manifest-checksums=SHA256
pg_verifybackup --quiet "$copy"
test ! -f "$copy/standby.signal"
test ! -f "$copy/recovery.signal"
printf 'local all postgres peer\n' > "$root/pg_hba.conf"

# Start only on a private Unix socket, with logical subscriptions and network
# listeners disabled. Never attach the copy to any serving application.
stop_copy() {
    if test -f "$copy/postmaster.pid"; then
        pg_ctl -D "$copy" -m fast -w -t 15 stop >/dev/null
    fi
}
trap stop_copy EXIT
options="-c listen_addresses= -c unix_socket_directories=$root -c port=16543 -c hba_file=$root/pg_hba.conf"
options="$options -c max_logical_replication_workers=0 -c default_transaction_read_only=on -c shared_buffers=16MB"
pg_ctl -D "$copy" -o "$options" -l "$root/restore.log" -w -t 20 start >/dev/null
restored=$(inventory "$root" 16543)
test "$original" = "$restored"
stop_copy
test ! -f "$copy/postmaster.pid"
trap - EXIT
printf 'verified-ciphertext-restore\n'
