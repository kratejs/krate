import { Badge } from "@krate/components";
import type { Status } from "../lib/customer";
import { capitalize } from "../lib/format";

const VARIANTS = { active: "success", trial: "warning", canceled: "secondary" } as const;

export default function StatusBadge({ status }: { status: Status }) {
  return <Badge variant={VARIANTS[status]}>{capitalize(status)}</Badge>;
}
