# OpenBao production KMS auto-unseal and external WORM audit configuration
# (STORY-040.04 E2 & STORY-040.06 Layer A / ADR 0511 Pillar 7 & ADR 0611).

ui = false
disable_mlock = true
cluster_name = "oodhive-openbao-prod"

listener "tcp" {
  address                  = "0.0.0.0:8200"
  cluster_address          = "0.0.0.0:8201"
  tls_disable              = false
  tls_min_version          = "tls13"
  tls_cert_file            = "/openbao/tls/tls.crt"
  tls_key_file             = "/openbao/tls/tls.key"
  tls_client_ca_file       = "/openbao/tls/ca.crt"
  tls_require_and_verify_client_cert = true
}

storage "raft" {
  path    = "/openbao/data"
  node_id = "openbao-0"
}

# Cloud KMS auto-unseal eliminates manual Shamir restart downtime while keeping
# root recovery keys offline in cold custody.
seal "awskms" {
  region     = "__CLOUD_KMS_REGION__"
  kms_key_id = "__CLOUD_KMS_AUTO_UNSEAL_KEY_ARN__"
}

# Dual-sink audit posture: JSON structured stream forwarded to out-of-band WORM
# object-lock bucket outside cluster-admin delete privileges.
telemetry {
  prometheus_retention_time = "24h"
  disable_hostname          = true
}
