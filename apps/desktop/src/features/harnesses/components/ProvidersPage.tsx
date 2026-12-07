import type { HarnessInfo } from "@kunecodes/shared";
import {
    ArrowClockwiseIcon,
    ArrowCircleUpIcon,
    ArrowSquareOutIcon,
    CheckCircleIcon,
    WarningCircleIcon
} from "@phosphor-icons/react";
import { useEffect, type ReactNode } from "react";
import { HARNESS_IDS, HarnessIcon, harnessLabel } from "@/features/harnesses/components/HarnessIcon";
import { checkHarnesses, updateHarness, useHarnesses } from "@/features/harnesses/store";
import { matchesQuery } from "@/features/settings/search";
import { cn } from "@/lib/cn";
import { openLink } from "@/lib/links";
import { Button, Skeleton, Tooltip } from "@/ui";

export const PROVIDERS_LABEL = "Providers";

const KEYWORDS = ["agent", "harness", "cli", "install", "update", "upgrade", "version", "latest"];

// Opening the page reuses a check this recent instead of asking again.
const RECHECK_AFTER = 5 * 60_000;

const INSTALL_GUIDES: Record<string, string> = {
    claude: "https://code.claude.com/docs/en/setup"
};

export function providerIds(): string[] {
    return useHarnesses.getState().infos?.map((info) => info.id) ?? HARNESS_IDS;
}

export function filterProviders(ids: readonly string[], query: string): string[] {
    return ids.filter((id) => matchesQuery(query, [harnessLabel(id), id, PROVIDERS_LABEL, ...KEYWORDS]));
}

export function ProvidersPage({ query }: { query: string }) {
    const infos = useHarnesses((s) => s.infos);

    useEffect(() => {
        void checkHarnesses(RECHECK_AFTER);
    }, []);

    if (!infos) {
        return (
            <div className="flex flex-col gap-3 pt-2">
                {filterProviders(HARNESS_IDS, query).map((id) => (
                    <Skeleton key={id} className="h-16" />
                ))}
            </div>
        );
    }

    const shown = new Set(filterProviders(infos.map((info) => info.id), query));
    return (
        <div className="flex flex-col gap-3 pt-2">
            {infos
                .filter((info) => shown.has(info.id))
                .map((info) => (
                    <ProviderCard key={info.id} info={info} />
                ))}
        </div>
    );
}

function ProviderCard({ info }: { info: HarnessInfo }) {
    const label = harnessLabel(info.id);
    const checking = useHarnesses((s) => s.checking);
    const updating = useHarnesses((s) => !!s.updating[info.id]);
    const guide = INSTALL_GUIDES[info.id];

    return (
        <section aria-label={label} className="rounded-md border border-border">
            <header className="flex items-center gap-3 px-4 py-3">
                <HarnessIcon harness={info.id} className="size-5" />
                <div className="min-w-0 flex-1">
                    <div className="flex items-baseline gap-2">
                        <h4 className="text-base font-medium text-text">{label}</h4>
                        {info.version && <span className="text-sm text-muted">v{info.version}</span>}
                    </div>
                    <p className="truncate text-sm text-muted" title={info.path ?? undefined}>
                        {info.path ?? "Not installed, or not on your PATH"}
                    </p>
                </div>
                {info.path === null ? (
                    <div className="flex shrink-0 items-center gap-1.5">
                        {guide && (
                            <Button variant="ghost" size="xs" onClick={() => openLink(guide)}>
                                Install guide
                                <ArrowSquareOutIcon />
                            </Button>
                        )}
                        <Button variant="outline" size="xs" loading={checking} onClick={() => void checkHarnesses()}>
                            Check again
                        </Button>
                    </div>
                ) : (
                    <div className="flex shrink-0 items-center gap-2">
                        <UpdateStatus info={info} checking={checking} />
                        {info.updatable && (info.updateAvailable || info.latest === null) && (
                            <Button
                                variant={info.updateAvailable ? "default" : "outline"}
                                size="xs"
                                loading={updating}
                                onClick={() => void updateHarness(info.id)}
                            >
                                Update
                            </Button>
                        )}
                        {!info.updateAvailable && (
                            <Tooltip content="Check for updates">
                                <Button
                                    variant="ghost"
                                    size="icon-xs"
                                    aria-label={`Check ${label} for updates`}
                                    loading={checking}
                                    disabled={updating}
                                    onClick={() => void checkHarnesses()}
                                    className="text-muted hover:text-text"
                                >
                                    <ArrowClockwiseIcon />
                                </Button>
                            </Tooltip>
                        )}
                    </div>
                )}
            </header>
        </section>
    );
}

function UpdateStatus({ info, checking }: { info: HarnessInfo; checking: boolean }) {
    if (info.updateAvailable) {
        return (
            <Status icon={ArrowCircleUpIcon} className="text-accent">
                {info.latest} available
            </Status>
        );
    }
    if (info.latest !== null) {
        return (
            <Status icon={CheckCircleIcon} className="text-success">
                Up to date
            </Status>
        );
    }
    if (checking) return <Status className="text-muted">Checking for updates…</Status>;
    return (
        <Status icon={WarningCircleIcon} className="text-warning">
            Couldn't check for updates
        </Status>
    );
}

function Status({
    icon: Icon,
    className,
    children
}: {
    icon?: typeof CheckCircleIcon;
    className: string;
    children: ReactNode;
}) {
    return (
        <span role="status" className={cn("flex items-center gap-1 text-sm", className)}>
            {Icon && <Icon weight="fill" className="size-4" />}
            {children}
        </span>
    );
}
