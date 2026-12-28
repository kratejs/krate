import React from "react";
import type { FC } from "react";
import { ReactNode } from "react";
import { Props } from "./props";
export const A = (p: Props): ReactNode => <div>{p.x}</div>;
