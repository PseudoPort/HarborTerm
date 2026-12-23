export type Action =
  | "copy"
  | "search"
  | "findHost"
  | "newTab"
  | "newLocal"
  | "closePane"
  | "nextTab"
  | "previousTab"
  | "splitRight"
  | "splitDown"
  | "left"
  | "right"
  | "up"
  | "down"
  | "settings"
  | "biggerText"
  | "smallerText"
  | "normalText";

export const isMac = navigator.userAgent.includes("Mac");

// Ctrl with a letter belongs to the shell, so Windows needs Shift as well.
const keys: Record<string, Action> = isMac
  ? {
      "Cmd C": "copy",
      "Cmd F": "search",
      "Cmd K": "findHost",
      "Cmd T": "newTab",
      "Cmd N": "newLocal",
      "Cmd W": "closePane",
      "Cmd D": "splitRight",
      "Cmd Shift D": "splitDown",
      "Ctrl Tab": "nextTab",
      "Ctrl Shift Tab": "previousTab",
      "Cmd Alt ArrowLeft": "left",
      "Cmd Alt ArrowRight": "right",
      "Cmd Alt ArrowUp": "up",
      "Cmd Alt ArrowDown": "down",
      "Cmd ,": "settings",
      "Cmd +": "biggerText",
      "Cmd Shift +": "biggerText",
      "Cmd =": "biggerText",
      "Cmd -": "smallerText",
      "Cmd 0": "normalText",
    }
  : {
      "Ctrl Shift C": "copy",
      "Ctrl Shift F": "search",
      "Ctrl Shift K": "findHost",
      "Ctrl Shift T": "newTab",
      "Ctrl Shift N": "newLocal",
      "Ctrl Shift W": "closePane",
      "Ctrl Shift D": "splitRight",
      "Ctrl Shift E": "splitDown",
      "Ctrl Tab": "nextTab",
      "Ctrl Shift Tab": "previousTab",
      "Ctrl Shift ArrowLeft": "left",
      "Ctrl Shift ArrowRight": "right",
      "Ctrl Shift ArrowUp": "up",
      "Ctrl Shift ArrowDown": "down",
      "Ctrl ,": "settings",
      "Ctrl +": "biggerText",
      "Ctrl Shift +": "biggerText",
      "Ctrl =": "biggerText",
      "Ctrl -": "smallerText",
      "Ctrl 0": "normalText",
    };

export function actionOf(event: KeyboardEvent): Action | undefined {
  const parts = [
    event.metaKey && "Cmd",
    event.ctrlKey && "Ctrl",
    event.altKey && "Alt",
    event.shiftKey && "Shift",
    event.key.length === 1 ? event.key.toUpperCase() : event.key,
  ];
  return keys[parts.filter(Boolean).join(" ")];
}

/** The keys of an action, as a person reads them. */
export function hint(action: Action): string {
  const key = Object.keys(keys).find((key) => keys[key] === action) ?? "";
  return key.replaceAll(" ", "+");
}