import { lazy, Suspense, useCallback, useEffect, useRef, useState } from "react";
import { browserStepUp } from "./browserClient";
import { registerStepUpHandler, type StepUpRequest } from "./stepUpCoordinator";

const LazyStepUpModal = lazy(async () => {
  const { StepUpModal } = await import("./StepUpModal");
  return { default: StepUpModal };
});

interface ActivePrompt {
  readonly id: number;
  readonly request: StepUpRequest;
  readonly resolve: (verified: boolean) => void;
  cleanup?: () => void;
}

/**
 * Global non-unmounting host for `StepUpModal`. Mounted alongside the router so
 * any high-blast-radius mutation receiving `403 step_up_required` can verify a
 * fresh factor and transparently replay while preserving every form input.
 */
export function StepUpHost() {
  const [active, setActive] = useState<ActivePrompt | null>(null);
  const activeRef = useRef<ActivePrompt | null>(null);
  const nextId = useRef(0);

  const settle = useCallback((prompt: ActivePrompt, verified: boolean) => {
    if (activeRef.current?.id !== prompt.id) return;
    activeRef.current = null;
    prompt.cleanup?.();
    setActive(null);
    prompt.resolve(verified);
  }, []);

  useEffect(() => {
    const unregister = registerStepUpHandler((request) => {
      if (activeRef.current || request.signal.aborted) {
        return Promise.resolve(false);
      }
      return new Promise<boolean>((resolve) => {
        nextId.current += 1;
        const prompt: ActivePrompt = { id: nextId.current, request, resolve };
        const onAbort = () => {
          settle(prompt, false);
        };
        prompt.cleanup = () => {
          request.signal.removeEventListener("abort", onAbort);
        };
        activeRef.current = prompt;
        setActive(prompt);
        request.signal.addEventListener("abort", onAbort, { once: true });
      });
    });
    return () => {
      unregister();
      if (activeRef.current) {
        const pending = activeRef.current;
        activeRef.current = null;
        pending.cleanup?.();
        pending.resolve(false);
      }
    };
  }, [settle]);

  if (!active) return null;

  return (
    <Suspense fallback={null}>
      <LazyStepUpModal
        challenge={active.request.challenge}
        passkeyAvailable={false}
        onVerifyTotp={async (code) => {
          await browserStepUp(active.request.keyId, { kind: "totp", code }, active.request.signal);
          settle(active, true);
        }}
        onVerifyPassword={async (email, password) => {
          await browserStepUp(
            active.request.keyId,
            { kind: "password", email, password },
            active.request.signal,
          );
          settle(active, true);
        }}
        onCancel={() => {
          settle(active, false);
        }}
      />
    </Suspense>
  );
}
