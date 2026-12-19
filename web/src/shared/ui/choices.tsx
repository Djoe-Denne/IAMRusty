import { Box, Checkbox, FormControlLabel, Paper, Stack, TextField, Typography } from "@mui/material";
import { useId } from "react";

type ChoiceOption = { value: string; label: string; disabled?: boolean };

type ChoiceFieldProps = {
  label: string;
  options: readonly ChoiceOption[];
  value: string;
  onChange: (value: string) => void;
};

export function ChoiceField({ label, options, value, onChange }: Readonly<ChoiceFieldProps>) {
  const id = useId();
  return (
    <TextField
      fullWidth
      id={id}
      label={label}
      onChange={(event) => { onChange(event.target.value); }}
      select
      slotProps={{ select: { native: true }, inputLabel: { shrink: true } }}
      value={value}
    >
      {options.map((option) => (
        <option key={option.value} value={option.value} disabled={option.disabled}>
          {option.label}
        </option>
      ))}
    </TextField>
  );
}

function selectionLabel(count: number): string {
  if (count <= 0) return "Tous";
  const plural = count > 1 ? "s" : "";
  return `${String(count)} sélectionné${plural}`;
}

type FilterChecklistProps = {
  label: string;
  options: readonly ChoiceOption[];
  selected: readonly string[];
  onChange: (values: string[]) => void;
};

export function FilterChecklist({ label, options, selected, onChange }: Readonly<FilterChecklistProps>) {
  const countId = useId();
  const count = options.filter((option) => selected.includes(option.value)).length;
  return (
    <Paper component="details" variant="outlined" sx={{ bgcolor: "background.default" }}>
      <Box
        component="summary"
        aria-label={label}
        aria-describedby={countId}
        sx={(theme) => ({
          cursor: "pointer", minHeight: 44, px: 1.5, py: 1.25, fontWeight: 700, fontFamily: theme.typography.button.fontFamily,
          "&:focus-visible": { outline: "2px solid", outlineColor: "primary.main", outlineOffset: 3 },
        })}
      >
        <span>{label}</span>
        <Typography id={countId} component="span" variant="body2" color="text.secondary"
          sx={{ float: "right", ml: 1, fontFamily: "inherit" }}>
          {selectionLabel(count)}
        </Typography>
      </Box>
      <Stack role="group" aria-label={label} sx={{ px: 1.5, pb: 1, borderTop: 1, borderColor: "divider" }}>
        {options.map((option) => (
          <FormControlLabel
            key={option.value}
            label={option.label}
            control={
              <Checkbox
                checked={selected.includes(option.value)}
                disabled={option.disabled}
                onChange={(event) => {
                  const next = event.target.checked
                    ? [...selected, option.value]
                    : selected.filter((value) => value !== option.value);
                  onChange(next);
                }}
              />
            }
          />
        ))}
      </Stack>
    </Paper>
  );
}
