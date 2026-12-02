import { createContext } from "react";

export type MenuKind = "dropdown" | "context" | "submenu";

export const MenuKindContext = createContext<MenuKind>("dropdown");
