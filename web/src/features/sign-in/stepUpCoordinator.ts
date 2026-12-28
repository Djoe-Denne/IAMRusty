import type { StepUpChallengeInfo } from "./dpopPayload";

export interface StepUpRequest {
  readonly challenge: StepUpChallengeInfo;
  readonly keyId: string;
  readonly signal: AbortSignal;
}

type StepUpHandler = (request: StepUpRequest) => Promise<boolean>;

let activeHandler: StepUpHandler | null = null;

/** Register the live UI handler that prompts `StepUpModal` on `403 step_up_required`. */
export function registerStepUpHandler(handler: StepUpHandler): () => void {
  activeHandler = handler;
  return () => {
    if (activeHandler === handler) {
      activeHandler = null;
    }
  };
}

/** Prompt the active UI handler for a fresh `< 300 s` factor verification, if mounted. */
export async function requestRegisteredStepUp(request: StepUpRequest): Promise<boolean> {
  if (!activeHandler || request.signal.aborted) {
    return false;
  }
  return activeHandler(request);
}
