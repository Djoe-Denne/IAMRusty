import {
  Alert,
  Box,
  Checkbox,
  Chip,
  Divider,
  FormControlLabel,
  Paper,
  Stack,
  Typography,
} from "@mui/material";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { ActionButton } from "../../shared/ui/ActionButton";
import { ChoiceField } from "../../shared/ui/choices";
import {
  parseBulkProjectTransferOutcome,
  parseHiveResponsibilities,
  parseLifecycleSummary,
  parseManifestoResponsibilities,
  parseOrgTransfer,
  parseProjectTransfer,
  readErrorCode,
  type AccountLifecycleSummary,
  type HiveResponsibilitiesReport,
  type LifecycleTransport,
  type ManifestoResponsibilitiesReport,
  type OrgPendingTransfer,
  type OrgResponsibilityItem,
  type ProjectPendingTransfer,
  type ProjectResponsibilityItem,
  type SuccessionCandidate,
} from "./contract";

type ServiceLoad<T> =
  | { kind: "loading" }
  | { kind: "ready"; data: T }
  | { kind: "unavailable" };

export interface AccountLifecyclePanelProps {
  readonly transport: LifecycleTransport;
  readonly onSessionEnded: (nextMode: "suspended" | "pending_deletion") => void;
  readonly defaultExpanded?: boolean;
}

const PROJECT_STATUS_LABELS: Record<string, string> = {
  active: "Actif",
  archived: "Archivé",
  draft: "Brouillon",
  suspended: "Suspendu",
};

function formatDate(iso: string): string {
  const parsed = Date.parse(iso);
  if (!Number.isFinite(parsed)) return iso;
  return new Date(parsed).toLocaleString("fr-FR", {
    dateStyle: "medium",
    timeStyle: "short",
  });
}

function projectStatusLabel(status: string): string {
  return PROJECT_STATUS_LABELS[status] ?? status;
}

function pluralProjects(count: number, adjective: string): string {
  return count === 1 ? `1 projet ${adjective}` : `${String(count)} projets ${adjective}s`;
}

function candidateLabel(candidate: SuccessionCandidate): string {
  const base = candidate.display_label ?? candidate.user_id.slice(0, 8);
  return candidate.is_organization_admin ? `${base} (admin d’organisation)` : base;
}

function candidateOptions(candidates: readonly SuccessionCandidate[]) {
  return [
    { value: "", label: "Choisir un successeur…" },
    ...candidates.map((c) => ({ value: c.user_id, label: candidateLabel(c) })),
  ];
}

function formatSkippedBulkNote(skipped: number): string {
  if (skipped <= 0) return "";
  if (skipped === 1) return " (1 projet déjà pourvu d’un relais conservé intact)";
  return ` (${String(skipped)} projets déjà pourvus d’un relais conservés intacts)`;
}

function serviceChipLabel<T extends { readonly blocking_count: number }>(
  load: ServiceLoad<T>,
  domainLabel: string,
  blockingLabel: string,
): string {
  if (load.kind === "loading") return `${domainLabel} : chargement…`;
  if (load.kind === "unavailable") return `${domainLabel} : indisponible`;
  return `${blockingLabel} : ${String(load.data.blocking_count)}`;
}

function serviceChipColor<T extends { readonly blocking_count: number }>(
  load: ServiceLoad<T>,
): "error" | "warning" | "default" {
  if (load.kind === "unavailable") return "error";
  if (load.kind === "ready" && load.data.blocking_count > 0) return "warning";
  return "default";
}

function orgStatusLabel(org: OrgResponsibilityItem): string {
  if (org.archived) return "Archivée";
  return org.blocking ? "Responsabilité bloquante" : "Couverte";
}

function groupProjectsByOrg(
  organizations: readonly OrgResponsibilityItem[],
  projects: readonly ProjectResponsibilityItem[],
) {
  const knownOrgIds = new Set(organizations.map((o) => o.organization_id));
  const grouped = new Map<string, ProjectResponsibilityItem[]>();
  const orphanOrgProjects: ProjectResponsibilityItem[] = [];
  const standalone: ProjectResponsibilityItem[] = [];
  for (const proj of projects) {
    if (proj.organization_id) {
      if (knownOrgIds.has(proj.organization_id)) {
        const list = grouped.get(proj.organization_id) ?? [];
        list.push(proj);
        grouped.set(proj.organization_id, list);
      } else {
        orphanOrgProjects.push(proj);
      }
    } else {
      standalone.push(proj);
    }
  }
  return { grouped, orphanOrgProjects, standalone };
}

function collectBulkCandidates(bulkEligibleProjects: readonly ProjectResponsibilityItem[]): SuccessionCandidate[] {
  const byId = new Map<string, SuccessionCandidate>();
  for (const proj of bulkEligibleProjects) {
    for (const candidate of proj.eligible_successors) {
      if (!byId.has(candidate.user_id)) byId.set(candidate.user_id, candidate);
    }
  }
  return [...byId.values()].sort(
    (a, b) => Number(b.is_organization_admin) - Number(a.is_organization_admin),
  );
}

interface IncomingTransfersSectionProps {
  readonly incomingOrgTransfers: readonly OrgPendingTransfer[];
  readonly incomingProjectTransfers: readonly ProjectPendingTransfer[];
  readonly busyAction: boolean;
  readonly onRespond: (scope: "organization" | "project", transferId: string, decision: "accept" | "decline") => void;
}

function IncomingTransfersSection({
  incomingOrgTransfers,
  incomingProjectTransfers,
  busyAction,
  onRespond,
}: IncomingTransfersSectionProps) {
  if (incomingOrgTransfers.length === 0 && incomingProjectTransfers.length === 0) return null;
  return (
    <Paper variant="outlined" sx={{ p: { xs: 2, sm: 3 } }}>
      <Stack spacing={2}>
        <Typography variant="h5" component="h2">Invitations de relais reçues</Typography>
        {incomingOrgTransfers.map((tr) => (
          <Paper key={tr.transfer_id} variant="outlined" sx={{ p: 2, bgcolor: "background.default" }}>
            <Stack spacing={1.5}>
              <Typography variant="subtitle1" component="h3" sx={{ fontWeight: 700 }}>
                Organisation : {tr.organization_name} ({tr.target_role === "owner" ? "Propriétaire" : "Administrateur"})
              </Typography>
              <Typography variant="body2" color="text.secondary">
                Expire le {formatDate(tr.expires_at)}. Accepter ne rouvre pas automatiquement une organisation archivée.
              </Typography>
              <Stack direction={{ xs: "column", sm: "row" }} spacing={1}>
                <ActionButton
                  disabled={busyAction}
                  onClick={() => { onRespond("organization", tr.transfer_id, "accept"); }}
                >
                  Accepter le relais ({tr.organization_name})
                </ActionButton>
                <ActionButton
                  emphasis="secondary"
                  disabled={busyAction}
                  onClick={() => { onRespond("organization", tr.transfer_id, "decline"); }}
                >
                  Décliner ({tr.organization_name})
                </ActionButton>
              </Stack>
            </Stack>
          </Paper>
        ))}
        {incomingProjectTransfers.map((tr) => (
          <Paper key={tr.transfer_id} variant="outlined" sx={{ p: 2, bgcolor: "background.default" }}>
            <Stack spacing={1.5}>
              <Typography variant="subtitle1" component="h3" sx={{ fontWeight: 700 }}>
                Projet : {tr.project_name}
              </Typography>
              <Typography variant="body2" color="text.secondary">
                Expire le {formatDate(tr.expires_at)}.
              </Typography>
              <Stack direction={{ xs: "column", sm: "row" }} spacing={1}>
                <ActionButton
                  disabled={busyAction}
                  onClick={() => { onRespond("project", tr.transfer_id, "accept"); }}
                >
                  Accepter le projet ({tr.project_name})
                </ActionButton>
                <ActionButton
                  emphasis="secondary"
                  disabled={busyAction}
                  onClick={() => { onRespond("project", tr.transfer_id, "decline"); }}
                >
                  Décliner ({tr.project_name})
                </ActionButton>
              </Stack>
            </Stack>
          </Paper>
        ))}
      </Stack>
    </Paper>
  );
}

export function AccountLifecyclePanel({
  transport,
  onSessionEnded,
  defaultExpanded = false,
}: Readonly<AccountLifecyclePanelProps>) {
  const [expanded, setExpanded] = useState(defaultExpanded);
  const [summary, setSummary] = useState<AccountLifecycleSummary | null>(null);
  const [hive, setHive] = useState<ServiceLoad<HiveResponsibilitiesReport>>({ kind: "loading" });
  const [manifesto, setManifesto] = useState<ServiceLoad<ManifestoResponsibilitiesReport>>({ kind: "loading" });
  const [incomingOrgTransfers, setIncomingOrgTransfers] = useState<readonly OrgPendingTransfer[]>([]);
  const [incomingProjectTransfers, setIncomingProjectTransfers] = useState<readonly ProjectPendingTransfer[]>([]);
  const [orgSelections, setOrgSelections] = useState<Record<string, string>>({});
  const [projectSelections, setProjectSelections] = useState<Record<string, string>>({});
  const [bulkNomineeId, setBulkNomineeId] = useState("");
  const [archiveConfirmOrgId, setArchiveConfirmOrgId] = useState<string | null>(null);
  const [archiveConfirmProjectId, setArchiveConfirmProjectId] = useState<string | null>(null);
  const [acknowledgeIrreversible, setAcknowledgeIrreversible] = useState(false);
  const [busyAction, setBusyAction] = useState(false);
  const [statusMessage, setStatusMessage] = useState<string | null>(null);
  const [errorMessage, setErrorMessage] = useState<string | null>(null);
  const abortRef = useRef<AbortController | null>(null);
  const actionAbortRef = useRef<AbortController | null>(null);
  const busyRef = useRef(false);

  const loadAll = useCallback(() => {
    abortRef.current?.abort();
    const controller = new AbortController();
    abortRef.current = controller;
    const { signal } = controller;

    // Load each service independently so Hive and Manifesto appear progressively as each responds (STORY-015 E1).
    void transport("/iam/api/me/lifecycle", "GET", signal)
      .then((res) => {
        if (signal.aborted) return;
        if (res.status === 200) {
          const parsed = parseLifecycleSummary(res.value);
          if (parsed) setSummary(parsed);
        }
      })
      .catch(() => { /* Non-fatal summary probe; action endpoints remain authoritative. */ });

    void transport("/hive/api/me/responsibilities", "GET", signal)
      .then((res) => {
        if (signal.aborted) return;
        const parsed = res.status === 200 ? parseHiveResponsibilities(res.value) : null;
        setHive(parsed ? { kind: "ready", data: parsed } : { kind: "unavailable" });
      })
      .catch(() => {
        if (!signal.aborted) setHive({ kind: "unavailable" });
      });

    void transport("/manifesto/api/me/responsibilities", "GET", signal)
      .then((res) => {
        if (signal.aborted) return;
        const parsed = res.status === 200 ? parseManifestoResponsibilities(res.value) : null;
        setManifesto(parsed ? { kind: "ready", data: parsed } : { kind: "unavailable" });
      })
      .catch(() => {
        if (!signal.aborted) setManifesto({ kind: "unavailable" });
      });

    void transport("/hive/api/me/succession-transfers", "GET", signal)
      .then((res) => {
        if (signal.aborted || res.status !== 200 || typeof res.value !== "object" || res.value === null
          || !("transfers" in res.value) || !Array.isArray(res.value.transfers)) return;
        const parsed = res.value.transfers.map(parseOrgTransfer).filter((t): t is OrgPendingTransfer => t !== null);
        setIncomingOrgTransfers(parsed);
      })
      .catch(() => { /* Leave empty on transient read failure. */ });

    void transport("/manifesto/api/me/succession-transfers", "GET", signal)
      .then((res) => {
        if (signal.aborted || res.status !== 200 || typeof res.value !== "object" || res.value === null
          || !("transfers" in res.value) || !Array.isArray(res.value.transfers)) return;
        const parsed = res.value.transfers
          .map(parseProjectTransfer)
          .filter((t): t is ProjectPendingTransfer => t !== null);
        setIncomingProjectTransfers(parsed);
      })
      .catch(() => { /* Leave empty on transient read failure. */ });
  }, [transport]);

  useEffect(() => {
    if (expanded) loadAll();
    return () => {
      abortRef.current?.abort();
      actionAbortRef.current?.abort();
    };
  }, [expanded, loadAll]);

  const organizations = useMemo(() => (hive.kind === "ready" ? hive.data.organizations : []), [hive]);
  const projects = useMemo(() => (manifesto.kind === "ready" ? manifesto.data.projects : []), [manifesto]);

  const projectsByOrg = useMemo(() => groupProjectsByOrg(organizations, projects), [organizations, projects]);

  const bulkEligibleProjects = useMemo(
    () => projects.filter((p) => p.blocking && p.requires_direct_project_transfer && !p.pending_transfer),
    [projects],
  );

  const bulkCandidates = useMemo(() => collectBulkCandidates(bulkEligibleProjects), [bulkEligibleProjects]);

  const anyUnavailable = hive.kind === "unavailable" || manifesto.kind === "unavailable";
  const stillLoading = hive.kind === "loading" || manifesto.kind === "loading";
  const totalBlockers = (hive.kind === "ready" ? hive.data.blocking_count : 0)
    + (manifesto.kind === "ready" ? manifesto.data.blocking_count : 0);
  const readyForAccountTransition = !stillLoading && !anyUnavailable && totalBlockers === 0;

  async function runAction(task: (signal: AbortSignal) => Promise<void>) {
    if (busyRef.current) return;
    busyRef.current = true;
    setBusyAction(true);
    setErrorMessage(null);
    setStatusMessage(null);
    actionAbortRef.current?.abort();
    const controller = new AbortController();
    actionAbortRef.current = controller;
    try {
      await task(controller.signal);
    } catch {
      if (!controller.signal.aborted) {
        setErrorMessage("L’opération n’a pas pu être confirmée. Actualisez puis réessayez.");
      }
    } finally {
      if (actionAbortRef.current === controller) {
        actionAbortRef.current = null;
      }
      busyRef.current = false;
      if (!controller.signal.aborted) {
        setBusyAction(false);
      }
    }
  }

  function handleNominateOrg(org: OrgResponsibilityItem) {
    if (org.pending_transfer) return;
    const nomineeId = orgSelections[org.organization_id];
    const nominee = org.eligible_successors.find((c) => c.user_id === nomineeId);
    if (!nominee) return;
    const role = org.required_responsibility === "owner" ? "owner" : "admin";
    void runAction(async (signal) => {
      const res = await transport(
        `/hive/api/organizations/${org.organization_id}/succession-transfers`,
        "POST",
        signal,
        {
          nominee_user_id: nominee.user_id,
          nominee_issuer: nominee.issuer,
          target_role: role,
        },
      );
      if (signal.aborted) return;
      if (res.status === 201) {
        setStatusMessage(`Invitation de relais envoyée pour ${org.organization_name} (valable 14 jours).`);
        loadAll();
      } else if (res.status === 409) {
        setErrorMessage("Un transfert en attente existe déjà pour ce rôle. Annulez-le d’abord.");
        loadAll();
      } else {
        setErrorMessage("Impossible d’envoyer l’invitation de relais pour cette organisation.");
      }
    });
  }

  function handleCancelOrgTransfer(org: OrgResponsibilityItem) {
    if (!org.pending_transfer) return;
    const transferId = org.pending_transfer.transfer_id;
    void runAction(async (signal) => {
      const res = await transport(
        `/hive/api/organizations/${org.organization_id}/succession-transfers/${transferId}/cancel`,
        "POST",
        signal,
        {},
      );
      if (signal.aborted) return;
      if (res.status === 200) {
        setStatusMessage(`Transfert en attente annulé pour ${org.organization_name}.`);
        loadAll();
      } else if (res.status === 409) {
        setErrorMessage("Ce transfert est déjà effectif et ne peut plus être annulé.");
        loadAll();
      } else {
        setErrorMessage("Impossible d’annuler ce transfert.");
      }
    });
  }

  function handleArchiveOrg(org: OrgResponsibilityItem) {
    void runAction(async (signal) => {
      const res = await transport(`/hive/api/organizations/${org.organization_id}/archive`, "POST", signal, {});
      if (signal.aborted) return;
      if (res.status === 200) {
        setArchiveConfirmOrgId(null);
        setStatusMessage(
          `Organisation ${org.organization_name} archivée. Ses projets actifs ont été archivés et leurs relais en attente effacés.`,
        );
        loadAll();
      } else if (res.status === 503) {
        setErrorMessage("Archivage impossible tant que le service de projets est indisponible.");
      } else {
        setErrorMessage("Impossible d’archiver cette organisation.");
      }
    });
  }

  function handleArchiveProject(proj: ProjectResponsibilityItem) {
    void runAction(async (signal) => {
      const res = await transport(`/manifesto/api/projects/${proj.project_id}/archive`, "POST", signal, {});
      if (signal.aborted) return;
      if (res.status === 200) {
        setArchiveConfirmProjectId(null);
        setStatusMessage(`Projet ${proj.project_name} archivé. Les transferts en attente associés ont été effacés.`);
        loadAll();
      } else {
        setErrorMessage(`Impossible d’archiver le projet ${proj.project_name}.`);
      }
    });
  }

  function handleNominateProject(proj: ProjectResponsibilityItem) {
    if (proj.pending_transfer) return;
    const nomineeId = projectSelections[proj.project_id];
    const nominee = proj.eligible_successors.find((c) => c.user_id === nomineeId);
    if (!nominee) return;
    void runAction(async (signal) => {
      const res = await transport(
        `/manifesto/api/projects/${proj.project_id}/succession-transfers`,
        "POST",
        signal,
        { nominee_user_id: nominee.user_id, nominee_issuer: nominee.issuer },
      );
      if (signal.aborted) return;
      if (res.status === 201) {
        setStatusMessage(`Invitation de relais envoyée pour le projet ${proj.project_name} (valable 14 jours).`);
        loadAll();
      } else if (res.status === 409) {
        setErrorMessage("Un transfert en attente existe déjà pour ce projet. Annulez-le d’abord.");
        loadAll();
      } else {
        setErrorMessage("Impossible d’envoyer l’invitation de relais pour ce projet.");
      }
    });
  }

  function handleBulkNominateProjects() {
    const nominee = bulkCandidates.find((c) => c.user_id === bulkNomineeId);
    if (!nominee || bulkEligibleProjects.length === 0) return;
    const allBlockingIds = projects
      .filter((p) => p.blocking && p.requires_direct_project_transfer)
      .map((p) => p.project_id);
    void runAction(async (signal) => {
      const res = await transport(
        "/manifesto/api/projects/succession-transfers/bulk",
        "POST",
        signal,
        {
          project_ids: allBlockingIds,
          nominee_user_id: nominee.user_id,
          nominee_issuer: nominee.issuer,
        },
      );
      if (signal.aborted) return;
      const outcome = res.status === 200 ? parseBulkProjectTransferOutcome(res.value) : null;
      if (outcome) {
        setBulkNomineeId("");
        const skippedNote = formatSkippedBulkNote(outcome.skipped_already_pending_project_ids.length);
        setStatusMessage(
          `Relais envoyé pour ${pluralProjects(outcome.created_transfers.length, "éligible")}${skippedNote}.`,
        );
        loadAll();
      } else {
        setErrorMessage("Impossible d’appliquer la nomination groupée.");
      }
    });
  }

  function handleCancelProjectTransfer(proj: ProjectResponsibilityItem) {
    if (!proj.pending_transfer) return;
    const transferId = proj.pending_transfer.transfer_id;
    void runAction(async (signal) => {
      const res = await transport(
        `/manifesto/api/projects/${proj.project_id}/succession-transfers/${transferId}/cancel`,
        "POST",
        signal,
        {},
      );
      if (signal.aborted) return;
      if (res.status === 200) {
        setStatusMessage(`Transfert en attente annulé pour ${proj.project_name}.`);
        loadAll();
      } else if (res.status === 409) {
        setErrorMessage("Ce transfert de projet est déjà effectif et ne peut plus être annulé.");
        loadAll();
      } else {
        setErrorMessage("Impossible d’annuler ce transfert de projet.");
      }
    });
  }

  function handleRespondTransfer(scope: "organization" | "project", transferId: string, decision: "accept" | "decline") {
    const base = scope === "organization" ? "/hive" : "/manifesto";
    void runAction(async (signal) => {
      const res = await transport(`${base}/api/succession-transfers/${transferId}/${decision}`, "POST", signal, {});
      if (signal.aborted) return;
      if (res.status === 200) {
        setStatusMessage(
          decision === "accept"
            ? "Relais de responsabilité accepté. Les ressources archivées restent archivées jusqu’à réouverture explicite."
            : "Invitation de relais déclinée.",
        );
        loadAll();
      } else {
        setErrorMessage("Cette invitation de relais n’est plus active ou ne peut pas être traitée.");
        loadAll();
      }
    });
  }

  function handleSuspendAccount() {
    void runAction(async (signal) => {
      const res = await transport("/iam/api/me/lifecycle/suspend", "POST", signal, {});
      if (signal.aborted) return;
      if (res.status === 200) {
        onSessionEnded("suspended");
        return;
      }
      const code = readErrorCode(res.value);
      if (res.status === 503 || code === "responsibility_check_unavailable") {
        setErrorMessage("Suspension impossible : toutes les responsabilités n’ont pas pu être vérifiées.");
      } else if (res.status === 409 || code === "unresolved_responsibilities") {
        setErrorMessage("Suspension refusée : résolvez d’abord toutes vos responsabilités bloquantes.");
      } else {
        setErrorMessage("Impossible de suspendre le compte pour le moment.");
      }
    });
  }

  function handleDeleteAccount() {
    if (!acknowledgeIrreversible) {
      setErrorMessage("Confirmez la case d’avertissement sur les effets irréversibles avant de supprimer le compte.");
      return;
    }
    void runAction(async (signal) => {
      const res = await transport("/iam/api/me/lifecycle/deletion", "POST", signal, {
        acknowledge_irreversible_effects: true,
      });
      if (signal.aborted) return;
      if (res.status === 200) {
        onSessionEnded("pending_deletion");
        return;
      }
      const code = readErrorCode(res.value);
      if (res.status === 503 || code === "responsibility_check_unavailable") {
        setErrorMessage("Suppression impossible : toutes les responsabilités n’ont pas pu être vérifiées.");
      } else if (res.status === 409 || code === "unresolved_responsibilities") {
        setErrorMessage("Suppression refusée : résolvez d’abord toutes vos responsabilités bloquantes.");
      } else {
        setErrorMessage("Impossible de demander la suppression du compte pour le moment.");
      }
    });
  }

  const graceDays = summary?.deletion_grace_days ?? 30;

  function renderProjectItem(proj: ProjectResponsibilityItem) {
    const selected = projectSelections[proj.project_id] ?? "";
    const canArchive = proj.blocking && (
      proj.allowed_actions.includes("archive_project") || proj.allowed_actions.includes("archive")
    );
    return (
      <Paper key={proj.project_id} variant="outlined" sx={{ p: 2, bgcolor: "background.default" }}>
        <Stack spacing={1.5}>
          <Stack spacing={1}>
            <Typography variant="subtitle1" component="h4" sx={{ fontWeight: 700 }}>
              {proj.project_name}
            </Typography>
            <Stack direction="row" spacing={1} useFlexGap sx={{ flexWrap: "wrap" }}>
              <Chip size="small" label={`Statut : ${projectStatusLabel(proj.status)}`} variant="outlined" />
              {proj.covered_by_org_inheritance && (
                <Chip size="small" color="success" label="Couvert par l’héritage d’organisation" />
              )}
              {proj.blocking && (
                <Chip size="small" color="warning" label="Transfert direct requis" />
              )}
            </Stack>
          </Stack>
          {proj.pending_transfer && (
            <Alert severity="info">
              <Stack spacing={1}>
                <Typography variant="body2">
                  Relais en attente (valable jusqu’au {formatDate(proj.pending_transfer.expires_at)}) — ne débloque la suspension ou suppression qu’une fois accepté.
                </Typography>
                <Box>
                  <ActionButton
                    emphasis="secondary"
                    size="small"
                    disabled={busyAction}
                    onClick={() => { handleCancelProjectTransfer(proj); }}
                  >
                    Annuler le transfert en attente
                  </ActionButton>
                </Box>
              </Stack>
            </Alert>
          )}
          {proj.blocking && !proj.pending_transfer && proj.eligible_successors.length > 0 && (
            <Stack spacing={1.5} sx={{ alignItems: { xs: "stretch", sm: "flex-start" } }}>
              <Box sx={{ width: "100%" }}>
                <ChoiceField
                  label={`Successeur pour ${proj.project_name}`}
                  options={candidateOptions(proj.eligible_successors)}
                  value={selected}
                  onChange={(value) => {
                    setProjectSelections((prev) => ({ ...prev, [proj.project_id]: value }));
                  }}
                />
              </Box>
              <ActionButton
                emphasis="secondary"
                disabled={busyAction || !selected}
                onClick={() => { handleNominateProject(proj); }}
              >
                Proposer le relais
              </ActionButton>
            </Stack>
          )}
          {proj.blocking && !proj.pending_transfer && proj.eligible_successors.length === 0 && (
            <Typography variant="body2" color="text.secondary">
              Aucun successeur éligible sur ce projet : archivez-le pour libérer cette responsabilité.
            </Typography>
          )}
          {canArchive && (
            archiveConfirmProjectId !== proj.project_id ? (
              <Box>
                <ActionButton
                  emphasis="secondary"
                  color="error"
                  size="small"
                  disabled={busyAction}
                  onClick={() => { setArchiveConfirmProjectId(proj.project_id); }}
                >
                  Archiver {proj.project_name}
                </ActionButton>
              </Box>
            ) : (
              <Alert severity="warning">
                <Stack spacing={1.5}>
                  <Typography variant="body2">
                    Archiver <strong>{proj.project_name}</strong> lève ce blocage et annule tout transfert en attente sur ce projet.
                  </Typography>
                  <Stack direction={{ xs: "column", sm: "row" }} spacing={1}>
                    <ActionButton
                      color="error"
                      size="small"
                      disabled={busyAction}
                      onClick={() => { handleArchiveProject(proj); }}
                    >
                      Confirmer l’archivage du projet
                    </ActionButton>
                    <ActionButton
                      emphasis="quiet"
                      size="small"
                      disabled={busyAction}
                      onClick={() => { setArchiveConfirmProjectId(null); }}
                    >
                      Annuler
                    </ActionButton>
                  </Stack>
                </Stack>
              </Alert>
            )
          )}
        </Stack>
      </Paper>
    );
  }

  if (!expanded) {
    return (
      <Paper variant="outlined" sx={{ p: { xs: 2, sm: 3 } }} data-testid="account-lifecycle-panel">
        <Stack spacing={2}>
          <Box>
            <Typography variant="h5" component="h2">Cycle de vie du compte et responsabilités</Typography>
            <Typography variant="body2" color="text.secondary">
              Vérifiez vos responsabilités sur vos organisations et projets, gérez les relais en attente ou préparez une suspension ou une suppression de compte.
            </Typography>
          </Box>
          <Box>
            <ActionButton
              emphasis="secondary"
              onClick={() => { setExpanded(true); }}
            >
              Préparer la suspension ou la suppression du compte
            </ActionButton>
          </Box>
        </Stack>
      </Paper>
    );
  }

  return (
    <Stack spacing={3}>
      <IncomingTransfersSection
        incomingOrgTransfers={incomingOrgTransfers}
        incomingProjectTransfers={incomingProjectTransfers}
        busyAction={busyAction}
        onRespond={handleRespondTransfer}
      />

      <Paper variant="outlined" sx={{ p: { xs: 2, sm: 3 } }} data-testid="account-lifecycle-panel">
        <Stack spacing={2.5} sx={{ overflowWrap: "anywhere" }}>
          <Stack direction={{ xs: "column", sm: "row" }} spacing={1} sx={{ justifyContent: "space-between", alignItems: { sm: "center" } }}>
            <Box>
              <Typography variant="h5" component="h2">Cycle de vie du compte et responsabilités</Typography>
              <Typography variant="body2" color="text.secondary">
                Avant de suspendre ou supprimer votre compte, transférez ou archivez vos responsabilités indispensables.
              </Typography>
            </Box>
            <ActionButton
              emphasis="secondary"
              disabled={busyAction}
              onClick={() => {
                setHive({ kind: "loading" });
                setManifesto({ kind: "loading" });
                loadAll();
              }}
            >
              Actualiser les responsabilités
            </ActionButton>
          </Stack>

          {statusMessage && <Alert severity="success" role="status">{statusMessage}</Alert>}
          {errorMessage && <Alert severity="error" role="alert">{errorMessage}</Alert>}

          <Stack direction="row" spacing={1} useFlexGap sx={{ flexWrap: "wrap" }}>
            <Chip
              size="small"
              label={serviceChipLabel(hive, "Organisations", "Organisations bloquantes")}
              color={serviceChipColor(hive)}
              variant="outlined"
            />
            <Chip
              size="small"
              label={serviceChipLabel(manifesto, "Projets", "Projets bloquants")}
              color={serviceChipColor(manifesto)}
              variant="outlined"
            />
          </Stack>

          {anyUnavailable && (
            <Alert severity="warning" role="alert">
              Au moins un service de responsabilités est momentanément indisponible. Une absence de réponse ne vaut jamais vérification complète : la suspension et la suppression restent bloquées.
            </Alert>
          )}

          {readyForAccountTransition && organizations.length === 0 && projects.length === 0 && (
            <Alert severity="success" role="status">
              Aucune responsabilité bloquante détectée.
            </Alert>
          )}

          {(organizations.length > 0 || projects.length > 0) && (
            <Typography variant="body2" color="text.secondary">
              Les administrateurs d’organisation éligibles sont suggérés en premier sans présélection. Les suggestions ne confèrent aucun droit tant que la nomination n’est pas envoyée et acceptée.
            </Typography>
          )}

          {bulkEligibleProjects.length >= 2 && bulkCandidates.length > 0 && (
            <Paper variant="outlined" sx={{ p: 2, bgcolor: "background.default" }}>
              <Stack spacing={1.5}>
                <Typography variant="subtitle2" component="h3">
                  Nomination groupée pour les {String(bulkEligibleProjects.length)} projets sans relais sélectionné
                </Typography>
                <Typography variant="body2" color="text.secondary">
                  Applique un successeur uniquement aux projets éligibles sans relais déjà en attente ; les relais existants restent intacts.
                </Typography>
                <Stack spacing={1.5} sx={{ alignItems: { xs: "stretch", sm: "flex-start" } }}>
                  <Box sx={{ width: "100%" }}>
                    <ChoiceField
                      label="Successeur groupé"
                      options={candidateOptions(bulkCandidates)}
                      value={bulkNomineeId}
                      onChange={setBulkNomineeId}
                    />
                  </Box>
                  <ActionButton
                    emphasis="secondary"
                    disabled={busyAction || !bulkNomineeId}
                    onClick={handleBulkNominateProjects}
                  >
                    Nommer sur les projets sans relais
                  </ActionButton>
                </Stack>
              </Stack>
            </Paper>
          )}

          {organizations.map((org) => {
            const childProjects = projectsByOrg.grouped.get(org.organization_id) ?? [];
            const selected = orgSelections[org.organization_id] ?? "";
            const canArchiveOrg = org.allowed_actions.includes("archive_organization")
              || org.allowed_actions.includes("archive");
            return (
              <Paper key={org.organization_id} variant="outlined" sx={{ p: 2 }}>
                <Stack spacing={2}>
                  <Stack direction={{ xs: "column", sm: "row" }} spacing={1} sx={{ justifyContent: "space-between", alignItems: { sm: "center" } }}>
                    <Typography variant="h6" component="h3">{org.organization_name}</Typography>
                    <Stack direction="row" spacing={1} useFlexGap sx={{ flexWrap: "wrap" }}>
                      <Chip
                        size="small"
                        label={orgStatusLabel(org)}
                        color={org.blocking ? "warning" : "success"}
                        variant="outlined"
                      />
                    </Stack>
                  </Stack>

                  {org.pending_transfer && (
                    <Alert severity="info">
                      <Stack spacing={1}>
                        <Typography variant="body2">
                          Transfert d’organisation en attente (expire le {formatDate(org.pending_transfer.expires_at)}) — l’organisation reste bloquante jusqu’à acceptation.
                        </Typography>
                        <Box>
                          <ActionButton
                            emphasis="secondary"
                            size="small"
                            disabled={busyAction}
                            onClick={() => { handleCancelOrgTransfer(org); }}
                          >
                            Annuler le transfert ({org.organization_name})
                          </ActionButton>
                        </Box>
                      </Stack>
                    </Alert>
                  )}

                  {!org.archived && org.blocking && (
                    <Stack spacing={1.5}>
                      {!org.pending_transfer && org.eligible_successors.length > 0 && (
                        <Stack spacing={1.5} sx={{ alignItems: { xs: "stretch", sm: "flex-start" } }}>
                          <Box sx={{ width: "100%" }}>
                            <ChoiceField
                              label={`Successeur pour ${org.organization_name}`}
                              options={candidateOptions(org.eligible_successors)}
                              value={selected}
                              onChange={(value) => {
                                setOrgSelections((prev) => ({ ...prev, [org.organization_id]: value }));
                              }}
                            />
                          </Box>
                          <ActionButton
                            emphasis="secondary"
                            disabled={busyAction || !selected}
                            onClick={() => { handleNominateOrg(org); }}
                          >
                            Proposer le relais d’organisation
                          </ActionButton>
                        </Stack>
                      )}

                      {canArchiveOrg && (
                        archiveConfirmOrgId !== org.organization_id ? (
                          <Box>
                            <ActionButton
                              emphasis="secondary"
                              color="error"
                              disabled={busyAction}
                              onClick={() => { setArchiveConfirmOrgId(org.organization_id); }}
                            >
                              Archiver {org.organization_name}
                            </ActionButton>
                          </Box>
                        ) : (
                          <Alert severity="warning">
                            <Stack spacing={1.5}>
                              <Typography variant="body2">
                                Archiver <strong>{org.organization_name}</strong> désactivera ses projets actifs ({String(childProjects.filter((p) => p.status !== "archived").length)}) et effacera leurs choix de relais en attente, sans révoquer les droits déjà effectifs.
                              </Typography>
                              <Stack direction={{ xs: "column", sm: "row" }} spacing={1}>
                                <ActionButton
                                  color="error"
                                  disabled={busyAction}
                                  onClick={() => { handleArchiveOrg(org); }}
                                >
                                  Confirmer l’archivage
                                </ActionButton>
                                <ActionButton
                                  emphasis="quiet"
                                  disabled={busyAction}
                                  onClick={() => { setArchiveConfirmOrgId(null); }}
                                >
                                  Annuler
                                </ActionButton>
                              </Stack>
                            </Stack>
                          </Alert>
                        )
                      )}
                    </Stack>
                  )}

                  {childProjects.length > 0 && (
                    <Stack spacing={1.5} sx={{ pl: { xs: 0, sm: 2 }, borderLeft: { sm: 2 }, borderColor: { sm: "divider" } }}>
                      <Typography variant="subtitle2" component="p" color="text.secondary">
                        Projets rattachés
                      </Typography>
                      {childProjects.map(renderProjectItem)}
                    </Stack>
                  )}
                </Stack>
              </Paper>
            );
          })}

          {projectsByOrg.orphanOrgProjects.length > 0 && (
            <Stack spacing={1.5}>
              <Typography variant="h6" component="h3">Projets rattachés à une organisation</Typography>
              {projectsByOrg.orphanOrgProjects.map(renderProjectItem)}
            </Stack>
          )}

          {projectsByOrg.standalone.length > 0 && (
            <Stack spacing={1.5}>
              <Typography variant="h6" component="h3">Projets personnels</Typography>
              {projectsByOrg.standalone.map(renderProjectItem)}
            </Stack>
          )}

          <Divider />

          <Stack spacing={2}>
            <Typography variant="h6" component="h3">Suspendre ou supprimer le compte</Typography>
            <Typography variant="body2" color="text.secondary">
              La suspension ferme immédiatement toutes vos sessions sans archiver vos ressources ; vous pouvez réactiver le compte à tout moment.
            </Typography>
            <Alert severity="warning">
              <Stack spacing={1}>
                <Typography variant="body2">
                  <strong>Effets irréversibles après le délai de grâce ({String(graceDays)} jours) :</strong>{" "}
                  la suppression masque immédiatement votre compte puis, à l’issue du délai, efface définitivement vos informations personnelles, remplace vos messages par « Deleted message » sans attribution ni pièce jointe, supprime vos brouillons solo non incorporés, et conserve les travaux partagés ou incorporés sous « Deleted account » sans anonymiser leur texte.
                </Typography>
                <Typography variant="body2">
                  <strong>Limites en cas d’annulation pendant le délai de grâce :</strong>{" "}
                  annuler la suppression rétablit votre compte sans annuler les transferts déjà acceptés, sans désarchiver les ressources archivées et sans annuler automatiquement les invitations de transfert encore en attente.
                </Typography>
              </Stack>
            </Alert>

            <FormControlLabel
              control={
                <Checkbox
                  checked={acknowledgeIrreversible}
                  onChange={(event) => { setAcknowledgeIrreversible(event.target.checked); }}
                />
              }
              label={`Je comprends que ces effets seront irréversibles après le délai de grâce de ${String(graceDays)} jours et qu’une annulation ne revient pas sur les transferts ni les archivages effectués.`}
            />

            <Stack direction={{ xs: "column", sm: "row" }} spacing={1.5}>
              <ActionButton
                emphasis="secondary"
                disabled={busyAction || !readyForAccountTransition}
                onClick={handleSuspendAccount}
              >
                Suspendre mon compte
              </ActionButton>
              <ActionButton
                color="error"
                disabled={busyAction || !readyForAccountTransition || !acknowledgeIrreversible}
                onClick={handleDeleteAccount}
              >
                Supprimer mon compte
              </ActionButton>
            </Stack>
          </Stack>
        </Stack>
      </Paper>
    </Stack>
  );
}
