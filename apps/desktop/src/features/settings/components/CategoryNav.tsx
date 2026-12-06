import { PAGES, type SettingsPage } from "@/features/settings/pages";
import { cn } from "@/lib/cn";

interface CategoryNavProps {
    active: string;
    onSelect: (pageId: string) => void;
    searching: boolean;
}

export function CategoryNav({ active, onSelect, searching }: CategoryNavProps) {
    return (
        <nav className="flex flex-col gap-0.5">
            {PAGES.map((page) => (
                <CategoryNavItem
                    key={page.id}
                    page={page}
                    current={!searching && page.id === active}
                    onSelect={() => onSelect(page.id)}
                />
            ))}
        </nav>
    );
}

interface CategoryNavItemProps {
    page: SettingsPage;
    current: boolean;
    onSelect: () => void;
}

function CategoryNavItem({
    page: { label, icon: Icon },
    current,
    onSelect
}: CategoryNavItemProps) {
    return (
        <button
            type="button"
            onClick={onSelect}
            aria-current={current ? "page" : undefined}
            className={cn(
                "flex h-7 cursor-pointer items-center gap-2 rounded-md px-2 text-left text-sm text-muted outline-none",
                "transition-[color,background-color]",
                "hover:bg-raised hover:text-text focus-visible:bg-raised focus-visible:text-text",
                "aria-[current=page]:bg-raised aria-[current=page]:font-medium aria-[current=page]:text-text"
            )}
        >
            <Icon className="size-3.5 shrink-0" />
            <span className="flex-1 truncate">{label}</span>
        </button>
    );
}
