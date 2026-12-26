{{- define "kind-minimal.web" -}}
- apiVersion: apps/v1
  kind: Deployment
  metadata:
    name: web
    namespace: {{ .Release.Namespace }}
    labels: {aiforall.dev/kind-minimal-compute: "true"}
    annotations:
      aiforall.dev/tls-leaf: mesh/web
      aiforall.dev/config-file: ""
  spec:
    replicas: 1
    strategy: {type: Recreate}
    selector:
      matchLabels: {app.kubernetes.io/name: web}
    template:
      metadata:
        labels: {app.kubernetes.io/name: web, app.kubernetes.io/part-of: aiforall, aiforall.dev/kind-minimal: "true"}
      spec:
        automountServiceAccountToken: false
        securityContext: {runAsNonRoot: true, runAsUser: 1000, runAsGroup: 1000, fsGroup: 1000, seccompProfile: {type: RuntimeDefault}}
        containers:
          - name: web
            image: {{ printf "%s:%s" .Values.variable.inventory.default.web.repository (required "buildTag required for web" .Values.buildTag) | quote }}
            imagePullPolicy: Never
            env:
              - {name: RUN_ENV, value: production}
              - {name: AIFORALL_WEB_TLS_CERT_PATH, value: /app/certs/web.crt}
              - {name: AIFORALL_WEB_TLS_KEY_PATH, value: /app/certs/web.key}
              - {name: AIFORALL_WEB_TLS_CLIENT_CA_PATH, value: /app/certs/ca.crt}
            ports: [{name: https, containerPort: 8085}]
            readinessProbe:
              tcpSocket: {port: https}
              periodSeconds: 5
            livenessProbe:
              tcpSocket: {port: https}
              periodSeconds: 10
            volumeMounts:
              - {name: certs, mountPath: /app/certs, readOnly: true}
            securityContext: {allowPrivilegeEscalation: false, readOnlyRootFilesystem: true, capabilities: {drop: [ALL]}}
            resources:
              requests: {cpu: 25m, memory: 32Mi}
              limits: {cpu: 250m, memory: 128Mi}
        volumes:
          - name: certs
            secret:
              secretName: kind-local-web-tls
              defaultMode: 0440
              items:
                - {key: web.crt, path: web.crt}
                - {key: web.key, path: web.key}
                - {key: ca.crt, path: ca.crt}
- apiVersion: v1
  kind: Service
  metadata:
    name: web
    namespace: {{ .Release.Namespace }}
  spec:
    selector: {app.kubernetes.io/name: web}
    ports: [{name: https, port: 8085, targetPort: https}]
- apiVersion: networking.k8s.io/v1
  kind: NetworkPolicy
  metadata:
    name: web-ingress
    namespace: {{ .Release.Namespace }}
  spec:
    podSelector:
      matchLabels: {app.kubernetes.io/name: web}
    policyTypes: [Ingress, Egress]
    ingress:
      - from:
          - podSelector:
              matchLabels: {app.kubernetes.io/name: envoy-mesh}
        ports: [{protocol: TCP, port: 8085}]
    egress: []
{{- end -}}
