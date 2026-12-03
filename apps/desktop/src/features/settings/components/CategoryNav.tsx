import type { SettingsCategory } from "@kunecodes/shared";
import { CATEGORIES, type CategoryDef } from "@/features/settings/registry";
import { cn } from "@/lib/cn";

interface CategoryNavProps {
    active: SettingsCategory;
    onSelect: (category: SettingsCategory) => void;
    searching: boolean;
}

export function CategoryNav({ active, onSelect, searching }: CategoryNavProps) {
    return (
        <nav className="flex flex-col gap-0.5">
            {CATEGORIES.map((category) => (
                <CategoryNavItem
                    key={category.id}
                    category={category}
                    current={!searching && category.id === active}
                    onSelect={() => onSelect(category.id)}
                />
            ))}
        </nav>
    );
}

interface CategoryNavItemProps {
    category: CategoryDef;
    current: boolean;
    onSelect: () => void;
}

function CategoryNavItem({
    category: { label, icon: Icon },
    current,
    onSelect
}: CategoryNavItemProps) {
    return (
        <button
            type="button"
            onClick={onSelect}
            aria-current={current ? "page" : undefined}
            className={cn(
                "flex h-8 cursor-pointer items-center gap-2 rounded-md px-2 text-left text-base text-muted outline-none",
                "transition-[color,background-color] duration-150 ease-out",
                "hover:bg-raised hover:text-text focus-visible:bg-raised focus-visible:text-text",
                "aria-[current=page]:bg-raised aria-[current=page]:text-text"
            )}
        >
            <Icon className="size-4 shrink-0" />
            <span className="flex-1 truncate">{label}</span>
        </button>
    );
}
