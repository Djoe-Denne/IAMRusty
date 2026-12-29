import {
  Alert,
  Box,
  Chip,
  Divider,
  Paper,
  Stack,
  TextField,
  Typography,
} from "@mui/material";
import { useCallback, useEffect, useMemo, useRef, useState, type SyntheticEvent } from "react";
import { ActionButton } from "../../shared/ui/ActionButton";
import { ChoiceField } from "../../shared/ui/choices";
import {
  parseContribution,
  parseProjectContributions,
  type ContributionKind,
  type LifecycleTransport,
  type ProjectContributionView,
} from "./contract";

export interface ProjectContributionsPanelProps {
  readonly projectId: string;
  readonly transport: LifecycleTransport;
}

const kindLabels: Record<ContributionKind, string> = {
  message: "Message",
  draft: "Brouillon",
  proposal: "Proposition",
  incorporated: "Travail incorporé",
};

type CreatableKind = "message" | "draft" | "proposal";

export function ProjectContributionsPanel({
  projectId,
  transport,
}: Readonly<ProjectContributionsPanelProps>) {
  const [items, setItems] = useState<readonly ProjectContributionView[]>([]);
  const [loading, setLoading] = useState(true);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [kind, setKind] = useState<CreatableKind>("message");
  const [title, setTitle] = useState("");
  const [body, setBody] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const abortRef = useRef<AbortController | null>(null);
  const actionAbortRef = useRef<AbortController | null>(null);
  const busyRef = useRef(false);

  const load = useCallback(() => {
    abortRef.current?.abort();
    const controller = new AbortController();
    abortRef.current = controller;
    void transport(`/manifesto/api/projects/${projectId}/contributions`, "GET", controller.signal)
      .then((res) => {
        if (controller.signal.aborted) return;
        if (res.status === 200) {
          const parsed = parseProjectContributions(res.value, projectId);
          if (parsed) {
            setLoadError(null);
            setItems(parsed);
            return;
          }
        }
        setLoadError("Impossible de charger les contributions de ce projet.");
      })
      .catch(() => {
        if (!controller.signal.aborted) {
          setLoadError("Impossible de charger les contributions de ce projet.");
        }
      })
      .finally(() => {
        if (!controller.signal.aborted) setLoading(false);
      });
  }, [projectId, transport]);

  useEffect(() => {
    load();
    return () => {
      abortRef.current?.abort();
      actionAbortRef.current?.abort();
    };
  }, [load]);

  const { roots, repliesByParent } = useMemo(() => {
    const byParent = new Map<string, ProjectContributionView[]>();
    const top: ProjectContributionView[] = [];
    for (const item of items) {
      if (item.parent_id) {
        const list = byParent.get(item.parent_id) ?? [];
        list.push(item);
        byParent.set(item.parent_id, list);
      } else {
        top.push(item);
      }
    }
    return { roots: top, repliesByParent: byParent };
  }, [items]);

  async function handleSubmit(event: SyntheticEvent<HTMLFormElement>) {
    event.preventDefault();
    if (!body.trim() || busyRef.current) return;
    busyRef.current = true;
    setBusy(true);
    setError(null);
    actionAbortRef.current?.abort();
    const controller = new AbortController();
    actionAbortRef.current = controller;
    try {
      const res = await transport(
        `/manifesto/api/projects/${projectId}/contributions`,
        "POST",
        controller.signal,
        {
          kind,
          ...(title.trim() ? { title: title.trim() } : {}),
          body: body.trim(),
        },
      );
      if (controller.signal.aborted) return;
      if (res.status === 201 && parseContribution(res.value)) {
        setTitle("");
        setBody("");
        load();
      } else {
        setError("Impossible de publier cette contribution.");
      }
    } catch {
      if (!controller.signal.aborted) setError("Impossible de confirmer la publication.");
    } finally {
      if (actionAbortRef.current === controller) actionAbortRef.current = null;
      busyRef.current = false;
      if (!controller.signal.aborted) setBusy(false);
    }
  }

  async function handleIncorporate(contributionId: string) {
    if (busyRef.current) return;
    busyRef.current = true;
    setBusy(true);
    setError(null);
    actionAbortRef.current?.abort();
    const controller = new AbortController();
    actionAbortRef.current = controller;
    try {
      const res = await transport(
        `/manifesto/api/projects/${projectId}/contributions/${contributionId}/incorporate`,
        "POST",
        controller.signal,
        {},
      );
      if (controller.signal.aborted) return;
      if (res.status === 200) {
        load();
      } else {
        setError("Impossible d’incorporer cette contribution.");
      }
    } catch {
      if (!controller.signal.aborted) setError("Erreur lors de l’incorporation.");
    } finally {
      if (actionAbortRef.current === controller) actionAbortRef.current = null;
      busyRef.current = false;
      if (!controller.signal.aborted) setBusy(false);
    }
  }

  function renderCard(item: ProjectContributionView, isReply = false, visited: ReadonlySet<string> = new Set()) {
    if (visited.has(item.id)) return null;
    const nextVisited = new Set(visited);
    nextVisited.add(item.id);
    const replies = repliesByParent.get(item.id) ?? [];
    const isDeletedAccount = !item.deleted_placeholder && item.author_display_label === "Deleted account";
    return (
      <Paper
        key={item.id}
        variant="outlined"
        sx={{
          p: 2,
          bgcolor: isReply ? "background.default" : "background.paper",
          ml: isReply ? { xs: 1.5, sm: 3 } : 0,
        }}
        data-testid={`contribution-${item.id}`}
      >
        <Stack spacing={1}>
          <Stack spacing={0.5}>
            <Stack direction="row" spacing={1} useFlexGap sx={{ flexWrap: "wrap", alignItems: "center" }}>
              <Chip size="small" label={kindLabels[item.kind]} variant="outlined" />
              {!item.deleted_placeholder && item.author_display_label && (
                <Typography
                  variant="subtitle2"
                  component="span"
                  lang={isDeletedAccount ? "en" : undefined}
                >
                  {item.author_display_label}
                </Typography>
              )}
            </Stack>
            {isDeletedAccount && (
              <Typography variant="caption" color="text.secondary">
                Contenu partagé conservé tel quel (non anonymisé)
              </Typography>
            )}
          </Stack>

          {!item.deleted_placeholder && item.title && (
            <Typography variant="subtitle1" component="h3" sx={{ fontWeight: 700 }}>
              {item.title}
            </Typography>
          )}

          <Typography
            variant="body1"
            color={item.deleted_placeholder ? "text.secondary" : "text.primary"}
            lang={item.deleted_placeholder ? "en" : undefined}
            sx={{ fontStyle: item.deleted_placeholder ? "italic" : "normal", whiteSpace: "pre-line" }}
          >
            {item.deleted_placeholder ? "Deleted message" : item.body}
          </Typography>

          {!item.deleted_placeholder && item.attachments.length > 0 && (
            <Stack direction="row" spacing={1} useFlexGap sx={{ flexWrap: "wrap" }}>
              {item.attachments.map((att) => (
                <Chip key={att.id} size="small" label={att.file_name} variant="outlined" />
              ))}
            </Stack>
          )}

          {!item.deleted_placeholder && (item.kind === "draft" || item.kind === "proposal") && (
            <Box>
              <ActionButton
                emphasis="secondary"
                size="small"
                disabled={busy}
                onClick={() => { void handleIncorporate(item.id); }}
              >
                Incorporer au projet
              </ActionButton>
            </Box>
          )}

          {replies.length > 0 && (
            <Stack spacing={1} sx={{ pt: 1 }}>
              {replies.map((reply) => renderCard(reply, true, nextVisited))}
            </Stack>
          )}
        </Stack>
      </Paper>
    );
  }

  function renderContributionsList() {
    if (loading) {
      return <Typography role="status" color="text.secondary">Chargement des contributions…</Typography>;
    }
    if (loadError) return null;
    if (roots.length === 0) {
      return <Typography variant="body2" color="text.secondary">Aucune contribution enregistrée pour le moment.</Typography>;
    }
    return <Stack spacing={1.5}>{roots.map((item) => renderCard(item))}</Stack>;
  }

  return (
    <Paper variant="outlined" lang="fr" sx={{ p: { xs: 2, sm: 3 } }} data-testid="project-contributions-panel">
      <Stack spacing={2.5} sx={{ overflowWrap: "anywhere" }}>
        <Typography variant="h5" component="h2">Discussions et contributions du projet</Typography>
        {error && <Alert severity="error" role="alert">{error}</Alert>}
        {loadError && (
          <Alert
            severity="error"
            role="alert"
            action={(
              <ActionButton emphasis="quiet" size="small" onClick={load}>
                Réessayer
              </ActionButton>
            )}
          >
            {loadError}
          </Alert>
        )}
        {renderContributionsList()}

        <Divider />

        <Stack component="form" spacing={2} onSubmit={(e) => { void handleSubmit(e); }} aria-busy={busy}>
          <Typography variant="subtitle1" component="h3" sx={{ fontWeight: 700 }}>
            Ajouter une contribution
          </Typography>
          <ChoiceField
            label="Type de contribution"
            value={kind}
            onChange={(value) => {
              if (value === "message" || value === "draft" || value === "proposal") {
                setKind(value);
              }
            }}
            options={[
              { value: "message", label: "Message" },
              { value: "draft", label: "Brouillon" },
              { value: "proposal", label: "Proposition" },
            ]}
          />
          {kind !== "message" && (
            <TextField
              label="Titre (facultatif)"
              value={title}
              onChange={(e) => { setTitle(e.target.value); }}
              fullWidth
              disabled={busy}
            />
          )}
          <TextField
            label="Contenu"
            value={body}
            onChange={(e) => { setBody(e.target.value); }}
            multiline
            minRows={2}
            required
            fullWidth
            disabled={busy}
          />
          <Box>
            <ActionButton type="submit" disabled={busy || !body.trim()}>
              Publier la contribution
            </ActionButton>
          </Box>
        </Stack>
      </Stack>
    </Paper>
  );
}
