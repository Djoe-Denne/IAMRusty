SELECT r.generation,
       EXISTS (SELECT 1 FROM public.iam_session_liveness_checkpoints WHERE challenge = $2) AS applied,
       e.auth_epoch AS account_epoch,
       s.issuer, s.user_id, s.auth_epoch AS session_epoch, s.public_jwk,
       s.expires_at, s.idle_expires_at, s.terminated, s.step_up_verified_at
FROM public.iam_session_liveness_ready r
LEFT JOIN public.iam_browser_session_admission s ON s.reference_hash = $3
LEFT JOIN public.iam_session_liveness_epochs e ON e.subject = s.user_id
WHERE r.configured_generation = $1
