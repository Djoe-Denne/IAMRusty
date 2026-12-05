import { Button, type ButtonProps } from "@mui/material";

const buttonVariants = { primary: "contained", secondary: "outlined", quiet: "text" } as const;

type ActionButtonProps = Omit<ButtonProps, "variant"> & {
  emphasis?: keyof typeof buttonVariants;
};

export function ActionButton({ emphasis = "primary", type = "button", ...props }: ActionButtonProps) {
  return <Button {...props} type={type} variant={buttonVariants[emphasis]} />;
}
