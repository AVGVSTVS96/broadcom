"use client";

import {
  EllipsisIcon,
  GaugeIcon,
  PauseIcon,
  PlayIcon,
  RotateCwIcon,
  Trash2Icon,
} from "lucide-react";
import { useState, useTransition } from "react";
import type { ReactNode } from "react";
import { toast } from "sonner";

import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogClose,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { Input } from "@/components/ui/input";
import { hatchStyle } from "@/components/viz/hatch";
import { fills, texts } from "@/components/viz/meter";
import {
  removeCredential,
  renewCredential,
  setCaps,
  setDisabled,
} from "@/features/accounts/actions";
import { SignIn } from "@/features/accounts/sign-in";
import { useLive } from "@/lib/live/client";
import { endsSoon, needsYou } from "@/lib/pool/accounts";
import type { Login, Row, State } from "@/lib/pool/accounts";
import { workingOn } from "@/lib/pool/pool";
import { creditTone, windowTone } from "@/lib/pool/tone";
import type { Tone } from "@/lib/pool/tone";
import type { Outcome } from "@/lib/proxy/attempt";
import type { LimitWindow } from "@/lib/proxy/schema";
import { useTime } from "@/lib/time/client";
import { ago, dollars, percent, plural } from "@/lib/time/format";
import { cn } from "@/lib/utils";

const dots = {
  cooling: "bg-over",
  disabled: "bg-faint",
  empty: "bg-bad",
  error: "bg-bad",
  limited: "bg-bad",
  low: "bg-over",
  next: "bg-brand",
  open: "bg-ok",
  "sign-in": "bg-over",
} as const satisfies Record<State["is"], string>;

const labels = {
  cooling: "Rate limited",
  disabled: "Disabled",
  empty: "Used up",
  error: "Sign-in failed",
  limited: "Weekly limit hit",
  low: "Running low",
  next: "Takes new work",
  open: "Has room",
  "sign-in": "Needs sign-in",
} as const satisfies Record<State["is"], string>;

const labelOf = (state: State) =>
  state.is === "limited" && state.window === "session" ? "Session limit hit" : labels[state.is];

const Cell = ({
  label,
  value,
  note,
  className,
  children,
}: {
  label: string;
  value?: ReactNode;
  note?: ReactNode;
  className?: string;
  children?: ReactNode;
}) => (
  <div className={cn("min-w-0 space-y-1.5", className)}>
    <div className="flex h-5 items-center justify-between gap-2 text-xs">
      <span className="truncate text-muted-foreground">{label}</span>
      {value === undefined ? null : <span className="text-sm tabular-nums">{value}</span>}
    </div>
    {children}
    {note === undefined ? null : <div className="text-xs text-muted-foreground">{note}</div>}
  </div>
);

const Bar = ({ value, tone, locked = false }: { value: number; tone: Tone; locked?: boolean }) => (
  <div
    className="h-1.5 overflow-hidden rounded-full bg-track"
    style={locked ? hatchStyle : undefined}
  >
    {locked ? null : (
      <div
        className={cn("h-full rounded-full transition-[width] duration-500", fills[tone])}
        style={{ width: `${Math.min(100, Math.max(0, value))}%` }}
      />
    )}
  </div>
);

const Line = ({
  id,
  name,
  state,
  label,
  plan,
  note,
  first,
  second,
  actions,
}: {
  id: string;
  name: string;
  state: State;
  label?: string | undefined;
  plan?: string | undefined;
  note?: string | undefined;
  first: ReactNode;
  second: ReactNode;
  actions?: ReactNode;
}) => (
  <div
    id={id}
    className="grid scroll-mt-6 grid-cols-[minmax(0,1fr)_minmax(0,1fr)_2rem] items-start gap-x-5 gap-y-3 py-4 target:-mx-3 target:rounded-lg target:bg-muted/50 target:px-3 wide:grid-cols-[minmax(0,1fr)_minmax(0,1.1fr)_minmax(0,0.8fr)_2rem] wide:gap-x-6"
  >
    <div className="col-span-2 min-w-0 wide:col-span-1">
      <div className="flex items-center gap-2">
        <span className={cn("size-2 shrink-0 rounded-full", dots[state.is])} />
        <span className={cn("truncate", state.is === "next" && "text-brand")}>{name}</span>
        {plan === undefined || plan === "" ? null : (
          <span className="shrink-0 text-sm text-muted-foreground">{plan}</span>
        )}
      </div>
      <div className="pl-4 text-sm text-pretty text-muted-foreground">
        {[label ?? labelOf(state), note].filter(Boolean).join(" · ")}
      </div>
    </div>
    <div className="col-span-3 min-w-0 sm:col-span-1">{first}</div>
    <div className="col-span-3 min-w-0 sm:max-wide:col-span-2 wide:col-span-1">{second}</div>
    <div className="col-start-3 row-start-1 -mt-1 flex justify-end wide:col-start-4">{actions}</div>
  </div>
);

const capOf = (text: string): number | null | undefined => {
  if (text.trim() === "") {
    return null;
  }

  const value = Number(text);

  return Number.isFinite(value) && value > 0 && value <= 100 ? value : undefined;
};

const capsNote = (login: Login | null) =>
  login === null
    ? []
    : [
        login.weeklyCap === null ? "" : `capped at ${percent(login.weeklyCap)} weekly`,
        login.sessionCap === null ? "" : `capped at ${percent(login.sessionCap)} 5-hour`,
      ].filter(Boolean);

const Caps = ({
  login,
  name,
  open,
  onOpenChange,
  act,
}: {
  login: Login;
  name: string;
  open: boolean;
  onOpenChange: (open: boolean) => void;
  act: (task: () => Promise<Outcome<unknown>>, done: string) => void;
}) => {
  const [weekly, setWeekly] = useState(login.weeklyCap?.toString() ?? "");
  const [session, setSession] = useState(login.sessionCap?.toString() ?? "");
  const weeklyCap = capOf(weekly);
  const sessionCap = capOf(session);
  const valid = weeklyCap !== undefined && sessionCap !== undefined;

  const fields = [
    { label: "Weekly cap", set: setWeekly, value: weekly },
    { label: "5-hour cap", set: setSession, value: session },
  ];

  return (
    <Dialog
      open={open}
      onOpenChange={(next) => {
        if (next) {
          setWeekly(login.weeklyCap?.toString() ?? "");
          setSession(login.sessionCap?.toString() ?? "");
        }

        onOpenChange(next);
      }}
    >
      <DialogContent className="p-5">
        <DialogHeader>
          <DialogTitle>Cap {name}</DialogTitle>
          <DialogDescription>
            Once its usage is past a cap, the pool sends it no new work until that window resets.
            Requests already running can still go over. Leave a field empty to follow the pool.
          </DialogDescription>
        </DialogHeader>
        <div className="flex flex-wrap gap-4">
          {fields.map((field) => (
            <label key={field.label} className="space-y-1.5">
              <span className="text-sm">{field.label}</span>
              <span className="flex items-center gap-2">
                <Input
                  type="number"
                  inputMode="decimal"
                  min={1}
                  max={100}
                  placeholder="pool"
                  className="h-9 w-24 tabular-nums"
                  value={field.value}
                  onChange={(event) => {
                    field.set(event.currentTarget.value);
                  }}
                />
                <span className="text-sm text-muted-foreground">%</span>
              </span>
            </label>
          ))}
        </div>
        {valid ? null : <span className="text-sm text-bad">A cap runs above 0 to 100%.</span>}
        <DialogFooter>
          <DialogClose render={<Button variant="ghost" />}>Cancel</DialogClose>
          <DialogClose
            render={<Button disabled={!valid} />}
            onClick={() => {
              if (weeklyCap === undefined || sessionCap === undefined) {
                return;
              }

              act(
                async () => await setCaps(login.name, sessionCap, weeklyCap),
                weeklyCap === null && sessionCap === null
                  ? `${name} follows the pool again`
                  : `${name} is capped`,
              );
            }}
          >
            Save
          </DialogClose>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
};

const Actions = ({ login, name, working }: { login: Login; name: string; working: number }) => {
  const [pending, startTransition] = useTransition();
  const [removing, setRemoving] = useState(false);
  const [capping, setCapping] = useState(false);

  const act = (task: () => Promise<Outcome<unknown>>, done: string) => {
    startTransition(async () => {
      const result = await task();

      if (result.ok) {
        toast.success(done);
      } else {
        toast.error(result.reason);
      }
    });
  };

  return (
    <>
      <DropdownMenu>
        <DropdownMenuTrigger
          render={
            <Button
              variant="ghost"
              size="icon-sm"
              aria-label={`Manage ${name}`}
              disabled={pending}
            />
          }
        >
          {pending ? <RotateCwIcon className="animate-spin" /> : <EllipsisIcon />}
        </DropdownMenuTrigger>
        <DropdownMenuContent align="end" className="w-44">
          <DropdownMenuItem
            onClick={() => {
              act(
                async () => await setDisabled(login.name, !login.disabled),
                login.disabled ? `${name} is enabled` : `${name} is disabled`,
              );
            }}
          >
            {login.disabled ? <PlayIcon /> : <PauseIcon />}
            {login.disabled ? "Enable" : "Disable"}
          </DropdownMenuItem>
          <DropdownMenuItem
            onClick={() => {
              act(async () => await renewCredential(login.name), `${name}'s sign-in is refreshed`);
            }}
          >
            <RotateCwIcon />
            Refresh sign-in
          </DropdownMenuItem>
          {login.provider === "claude" ? (
            <DropdownMenuItem
              onClick={() => {
                setCapping(true);
              }}
            >
              <GaugeIcon />
              Set cap…
            </DropdownMenuItem>
          ) : null}
          <DropdownMenuSeparator />
          <DropdownMenuItem
            variant="destructive"
            onClick={() => {
              setRemoving(true);
            }}
          >
            <Trash2Icon />
            Remove
          </DropdownMenuItem>
        </DropdownMenuContent>
      </DropdownMenu>
      <Caps login={login} name={name} open={capping} onOpenChange={setCapping} act={act} />
      <Dialog open={removing} onOpenChange={setRemoving}>
        <DialogContent className="p-5">
          <DialogHeader>
            <DialogTitle>Remove {name}?</DialogTitle>
            <DialogDescription>
              {working > 0
                ? `Its ${plural(working, "active session")} move to other accounts. `
                : ""}
              To use it again, sign in again.
            </DialogDescription>
          </DialogHeader>
          <DialogFooter>
            <DialogClose render={<Button variant="ghost" />}>Keep</DialogClose>
            <DialogClose
              render={<Button variant="destructive" />}
              onClick={() => {
                act(async () => await removeCredential(login.name), `${name} is removed`);
              }}
            >
              Remove
            </DialogClose>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </>
  );
};

const capReason = /^(?:Past its own|Waiting for its first usage reading)/u;

const heldByCap = (row: Row) =>
  (row.state.is === "cooling" || row.state.is === "limited") &&
  capReason.test(row.login?.cooling ?? "");

const planNote = (row: Row, working: number) => {
  if (row.state.is === "error") {
    return row.state.message;
  }

  const held = heldByCap(row) ? (row.login?.cooling ?? "") : "";

  const parts = [held, ...capsNote(row.login), working > 0 ? `${working} working` : ""].filter(
    Boolean,
  );

  return parts.length === 0 ? undefined : parts.join(" · ");
};

const UsageWindow = ({
  label,
  window,
  now,
}: {
  label: string;
  window: LimitWindow | null;
  now: number;
}) => {
  const { when } = useTime();

  if (window === null || window.used === null) {
    return <Cell label={label} value="–" note="No reading" />;
  }

  const locked = window.used >= window.cutoff;
  const tone = windowTone(window);

  return (
    <Cell
      label={label}
      value={
        <span className={tone === "ok" ? undefined : texts[tone]}>{percent(window.used)}</span>
      }
      note={
        window.resetsAt === null
          ? "No reset time"
          : `${locked ? "Back" : "Resets"} ${when(window.resetsAt, now)}`
      }
    >
      <Bar value={window.used} tone={tone} locked={locked} />
    </Cell>
  );
};

const SignedIn = ({ row, now }: { row: Row; now: number }) => {
  const { when } = useTime();
  const { login } = row;
  const until = row.account?.signInUntil ?? null;
  const ending = endsSoon(row, now);

  return (
    <Cell
      label="Signed in until"
      note={
        login !== null && (needsYou(row) || ending) ? (
          <SignIn
            provider={login.provider === "codex" ? "codex" : "claude"}
            target={login.name}
            trigger={
              <button
                type="button"
                className="-my-2 inline-block py-2 text-foreground underline underline-offset-4"
              >
                Sign in again
              </button>
            }
          />
        ) : undefined
      }
    >
      <div className={cn("text-sm tabular-nums", ending && "text-over-ink")}>
        {until === null ? "–" : when(until, now)}
      </div>
    </Cell>
  );
};

export const PlanLine = ({ row, now }: { row: Row; now: number }) => {
  const { account, login } = row;
  const sessions = useLive((live) => live.sessions);
  const working = workingOn(sessions).get(account?.id ?? null)?.length ?? 0;

  return (
    <Line
      id={account?.id ?? row.key}
      name={row.name}
      state={row.state}
      label={heldByCap(row) ? "Held at its cap" : undefined}
      plan={account?.plan}
      note={planNote(row, working)}
      first={
        <div className="space-y-3">
          <UsageWindow label="5-hour used" window={account?.fiveHour ?? null} now={now} />
          <UsageWindow label="Weekly used" window={account?.week ?? null} now={now} />
        </div>
      }
      second={<SignedIn row={row} now={now} />}
      actions={login === null ? null : <Actions login={login} name={row.name} working={working} />}
    />
  );
};

export const CreditLine = ({ row, now }: { row: Row; now: number }) => {
  const { when } = useTime();
  const { credit } = row;

  if (credit === null) {
    return null;
  }

  const tone = creditTone(credit.remaining, credit.allowance);

  return (
    <Line
      id={row.key}
      name={row.name}
      state={row.state}
      note={row.account === null ? "out of the pool" : "in the pool"}
      first={
        <Cell
          label="Left"
          value={
            <span className={tone === "ok" ? undefined : texts[tone]}>
              {dollars(credit.remaining)}
            </span>
          }
          note={`of ${dollars(credit.allowance)}`}
        >
          <Bar value={(credit.remaining / credit.allowance) * 100} tone={tone} />
        </Cell>
      }
      second={
        <Cell
          label="Ends"
          note={
            credit.lastRequestAt === null
              ? "Not used yet"
              : `Last used ${ago(credit.lastRequestAt, now)}`
          }
        >
          <div className="text-sm tabular-nums">{when(credit.expiresAt, now)}</div>
        </Cell>
      }
    />
  );
};
