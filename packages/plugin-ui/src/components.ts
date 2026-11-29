import type { FunctionComponent, ReactNode } from "react";
import type { JsonPrimitive, NodeType } from "./protocol.ts";

export type StackDirection = "row" | "column";
export type StackGap = "none" | "xs" | "sm" | "md" | "lg";
export type StackAlign = "start" | "center" | "end" | "stretch";
export type StackJustify = "start" | "center" | "end" | "between";
export type StackPadding = "none" | "sm" | "md" | "lg";
export type StackSurface = "none" | "card" | "inset";

export interface StackProps {
  direction?: StackDirection;
  gap?: StackGap;
  align?: StackAlign;
  justify?: StackJustify;
  wrap?: boolean;
  padding?: StackPadding;
  surface?: StackSurface;
  children?: ReactNode;
}

export type TextChild = string | number | boolean | null | undefined;
export type TextChildren = TextChild | Iterable<TextChildren>;

export interface TextProps {
  variant?: "body" | "caption" | "title" | "mono";
  tone?: "default" | "muted" | "success" | "warning" | "destructive";
  selectable?: boolean;
  role?: "header" | "alert";
  /** Direct text content only; nested components (including nested `<Text>`) are forbidden by the protocol. */
  children?: TextChildren;
}

export interface ButtonProps {
  label?: string;
  variant?: "primary" | "secondary" | "ghost";
  size?: "sm" | "md";
  disabled?: boolean;
  loading?: boolean;
  submit?: boolean;
  testID?: string;
  onPress?: () => void;
  children?: ReactNode;
}

export interface InputProps {
  value?: string;
  placeholder?: string;
  secret?: boolean;
  disabled?: boolean;
  keyboardType?: "default" | "url";
  name?: string;
  testID?: string;
  onChange?: (value: string) => void;
  onSubmit?: (value: string) => void;
}

export interface SelectOption {
  value: string;
  label: string;
}

export interface SelectProps {
  value?: string;
  options: SelectOption[];
  label?: string;
  disabled?: boolean;
  name?: string;
  testID?: string;
  onChange?: (value: string) => void;
}

export interface SwitchProps {
  value?: boolean;
  label?: string;
  disabled?: boolean;
  name?: string;
  testID?: string;
  onChange?: (value: boolean) => void;
}

export interface ListProps {
  emptyText?: string;
  children?: ReactNode;
}

export interface ListItemProps {
  title: string;
  subtitle?: string;
  accessory?: string;
  disabled?: boolean;
  onPress?: () => void;
  children?: ReactNode;
}

export interface FormProps {
  gap?: StackGap;
  onSubmit?: (values: Record<string, JsonPrimitive>) => void;
  children?: ReactNode;
}

export interface FieldProps {
  label?: string;
  hint?: string;
  error?: string;
  children?: ReactNode;
}

export interface BadgeProps {
  label: string;
  tone?: "neutral" | "success" | "warning";
}

export interface ProgressProps {
  value?: number;
  label?: string;
}

export interface DividerProps {
  orientation?: "horizontal" | "vertical";
}

function hostComponent<P extends object>(type: NodeType): FunctionComponent<P> {
  return type as unknown as FunctionComponent<P>;
}

export const Stack = hostComponent<StackProps>("Stack");
export const Text = hostComponent<TextProps>("Text");
export const Button = hostComponent<ButtonProps>("Button");
export const Input = hostComponent<InputProps>("Input");
export const Select = hostComponent<SelectProps>("Select");
export const Switch = hostComponent<SwitchProps>("Switch");
export const List = hostComponent<ListProps>("List");
export const ListItem = hostComponent<ListItemProps>("ListItem");
export const Form = hostComponent<FormProps>("Form");
export const Field = hostComponent<FieldProps>("Field");
export const Badge = hostComponent<BadgeProps>("Badge");
export const Progress = hostComponent<ProgressProps>("Progress");
export const Divider = hostComponent<DividerProps>("Divider");
