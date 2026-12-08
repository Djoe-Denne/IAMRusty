{{- define "kind-minimal.mailhog" -}}
- apiVersion: apps/v1
  kind: Deployment
  metadata:
    name: mailhog
    namespace: {{ .Release.Namespace }}
    labels: {aiforall.dev/kind-minimal-compute: "true"}
    annotations: {aiforall.dev/config-file: ""}
  spec:
    replicas: 1
    strategy: {type: Recreate}
    selector: {matchLabels: {app.kubernetes.io/name: mailhog}}
    template:
      metadata:
        labels: {app.kubernetes.io/name: mailhog, app.kubernetes.io/part-of: aiforall}
      spec:
        automountServiceAccountToken: false
        securityContext: {runAsNonRoot: true, runAsUser: 1000, runAsGroup: 1000, seccompProfile: {type: RuntimeDefault}}
        containers:
          - name: mailhog
            image: mailhog/mailhog@sha256:8d76a3d4ffa32a3661311944007a415332c4bb855657f4f6c57996405c009bea
            imagePullPolicy: IfNotPresent
            ports: [{name: smtp, containerPort: 1025}, {name: http, containerPort: 8025}]
            readinessProbe: {tcpSocket: {port: smtp}}
            livenessProbe: {tcpSocket: {port: http}}
            securityContext: {allowPrivilegeEscalation: false, readOnlyRootFilesystem: true, capabilities: {drop: [ALL]}}
            resources:
              requests: {cpu: 25m, memory: 32Mi}
              limits: {cpu: 250m, memory: 128Mi}
- apiVersion: v1
  kind: Service
  metadata: {name: mailhog, namespace: {{ .Release.Namespace }}}
  spec:
    selector: {app.kubernetes.io/name: mailhog}
    ports:
      - {name: smtp, port: 1025, targetPort: smtp}
      - {name: http, port: 8025, targetPort: http}
- apiVersion: networking.k8s.io/v1
  kind: NetworkPolicy
  metadata: {name: mailhog-telegraph, namespace: {{ .Release.Namespace }}}
  spec:
    podSelector: {matchLabels: {app.kubernetes.io/name: mailhog}}
    policyTypes: [Ingress, Egress]
    ingress:
      - from:
          - podSelector: {matchLabels: {app.kubernetes.io/name: telegraph}}
        ports: [{protocol: TCP, port: 1025}]
    egress: []
{{- end -}}
