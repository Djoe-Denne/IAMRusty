-- Layer D: PostgreSQL Honey-Tenant & Canary Audit Trigger (STORY-040.06 E4 / ADR 0511 Pillar 7.4).
-- Reserved nil-adjacent canary organization UUID never referenced by any legitimate workflow.
-- Any query touching this tenant emits a deterministic PostgreSQL security notice/log for
-- immediate 100%-confidence intrusion paging and automated role/session quarantine.

CREATE TABLE IF NOT EXISTS public.canary_security_tripwire (
    canary_organization_id UUID PRIMARY KEY,
    decoy_label TEXT NOT NULL,
    decoy_reference TEXT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

INSERT INTO public.canary_security_tripwire (canary_organization_id, decoy_label, decoy_reference)
VALUES (
    '00000000-0000-4000-8000-00000000ca4a'::uuid,
    'legacy-enterprise-vault-export',
    'CANARY-SQL-TRIPWIRE-INERT'
)
ON CONFLICT (canary_organization_id) DO NOTHING;

CREATE OR REPLACE FUNCTION public.notify_canary_tripwire()
RETURNS TRIGGER
LANGUAGE plpgsql
AS $$
BEGIN
    RAISE WARNING 'OODHIVE_HONEY_TOKEN_TRIGGERED severity=P0 confidence=100pct org=% role=% op=%',
        COALESCE(NEW.canary_organization_id, OLD.canary_organization_id),
        current_user,
        TG_OP;
    RETURN COALESCE(NEW, OLD);
END;
$$;

DROP TRIGGER IF EXISTS trg_canary_security_tripwire ON public.canary_security_tripwire;
CREATE TRIGGER trg_canary_security_tripwire
BEFORE INSERT OR UPDATE OR DELETE ON public.canary_security_tripwire
FOR EACH ROW EXECUTE FUNCTION public.notify_canary_tripwire();
