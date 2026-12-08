import { help } from "@/utils/helper";
import { help as relHelp } from "../utils/helper";
import type { HelperConfig } from "@/utils/helper";
import { z } from "zod";
import * as allUtils from "lodash";

// tea-guard:ignore size/func-lines -- fixture comment
export function compute(x: number, cfg: HelperConfig): number {
  const dyn = "./" + String(x);
  void import(dyn);
  if (x > 10 && cfg.enabled) {
    return help(x) + relHelp(x);
  }
  return z ? Number(Boolean(allUtils)) : 0;
}
