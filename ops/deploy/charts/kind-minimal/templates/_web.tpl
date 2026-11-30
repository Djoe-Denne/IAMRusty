{{- define "kind-minimal.web" -}}
- apiVersion: apps/v1
  kind: Deployment
  metadata:
    name: web
    namespace: {{ .Release.Namespace }}
    labels: {aiforall.dev/kind-minimal-compute: "true"}
    annotations: {aiforall.dev/config-file: ""}
  spec:
    replicas: 1
    strategy: {type: Recreate}
    selector:
      matchLabels: {app.kubernetes.io/name: web}
    template:
      metadata:
        labels: {app.kubernetes.io/name: web, app.kubernetes.io/part-of: aiforall}
      spec:
        automountServiceAccountToken: false
        securityContext: {runAsNonRoot: true, runAsUser: 1000, runAsGroup: 1000, seccompProfile: {type: RuntimeDefault}}
        containers:
          - name: web
            image: {{ printf "%s:%s" .Values.variable.inventory.default.web.repository (required "buildTag required for web" .Values.buildTag) | quote }}
            imagePullPolicy: Never
            ports: [{name: http, containerPort: 8085}]
            readinessProbe:
              httpGet: {path: /_web/health, port: http}
            livenessProbe:
              httpGet: {path: /_web/health, port: http}
            securityContext: {allowPrivilegeEscalation: false, readOnlyRootFilesystem: true, capabilities: {drop: [ALL]}}
            resources:
              requests: {cpu: 25m, memory: 32Mi}
              limits: {cpu: 250m, memory: 128Mi}
- apiVersion: v1
  kind: Service
  metadata:
    name: web
    namespace: {{ .Release.Namespace }}
  spec:
    selector: {app.kubernetes.io/name: web}
    ports: [{name: http, port: 8085, targetPort: http}]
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
