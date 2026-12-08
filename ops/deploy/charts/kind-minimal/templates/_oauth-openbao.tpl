{{- define "kind-minimal.oauth-agent" -}}
name: oauth-openbao-agent
image: {{ .Values.openbao.image | quote }}
imagePullPolicy: IfNotPresent
restartPolicy: Always
command: [bao, agent, -config=/run/oauth-agent/agent.hcl]
startupProbe:
  exec: {command: [test, -s, /run/oauth-openbao/token]}
  periodSeconds: 2
  failureThreshold: 30
securityContext: {allowPrivilegeEscalation: false, readOnlyRootFilesystem: true, capabilities: {drop: [ALL]}}
resources:
  requests: {cpu: 25m, memory: 32Mi}
  limits: {cpu: 250m, memory: 128Mi}
volumeMounts:
  - {name: oauth-openbao, mountPath: /run/oauth-openbao}
  - {name: oauth-openbao-agent, mountPath: /run/oauth-agent, readOnly: true}
  - {name: oauth-openbao-jwt, mountPath: /run/oauth-identity, readOnly: true}
  - {name: openbao-ca, mountPath: /run/openbao-ca, readOnly: true}
{{- end -}}

{{- define "kind-minimal.oauth-agent-resources" -}}
- apiVersion: v1
  kind: ServiceAccount
  metadata: {name: oauth-connect, namespace: {{ .Release.Namespace }}}
  automountServiceAccountToken: false
- apiVersion: v1
  kind: ConfigMap
  metadata: {name: kind-local-oauth-openbao-agent, namespace: {{ .Release.Namespace }}}
  data:
    agent.hcl: |
      exit_after_auth = false
      vault {
        address = "https://openbao.{{ .Release.Namespace }}.svc.cluster.local:8443"
        ca_cert = "/run/openbao-ca/ca.crt"
      }
      auto_auth {
        method "kubernetes" {
          config = {
            role = "oauth-connect"
            token_path = "/run/oauth-identity/jwt"
          }
        }
        sink "file" {
          config = {
            path = "/run/oauth-openbao/token"
            mode = 384 # 0600; OpenBao 2.6.2 expects an integer here.
          }
        }
      }
{{- end -}}
