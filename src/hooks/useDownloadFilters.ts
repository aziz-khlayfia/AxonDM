import { useMemo, useState } from "react";
import { currentLocale } from "../i18n";
import { categories, createdAt, displayName, DownloadItem, isActive } from "../models";

export const libraryFilters = ["All", "Active", "Unfinished", "Completed"];

const sorters = {
  newest: (a, b) => createdAt(b) - createdAt(a),
  oldest: (a, b) => createdAt(a) - createdAt(b),
  name: (a, b) => a.name.localeCompare(b.name, currentLocale()),
  largest: (a, b) => (b.total || b.downloaded) - (a.total || a.downloaded),
} satisfies Record<string, (a: DownloadItem, b: DownloadItem) => number>;
export type SortOrder = keyof typeof sorters;
export const sortOrders = Object.keys(sorters) as SortOrder[];

/** Every status belongs to exactly one of Active, Unfinished, and Completed. */
function matches(item: DownloadItem, filter: string) {
  switch (filter) {
    case "All":
      return true;
    case "Active":
      return isActive(item.status);
    case "Completed":
      return item.status === "Completed";
    case "Unfinished":
      return !isActive(item.status) && item.status !== "Completed";
    default:
      return item.category === filter;
  }
}

export function useDownloadFilters(items: DownloadItem[]) {
  const [filter, setFilter] = useState("All");
  const [query, setQuery] = useState("");
  const [sortOrder, setSortOrder] = useState(sortOrders[0]);

  const visible = useMemo(() => {
    const words = query.trim().toLowerCase();
    return items
      .filter(
        (item) =>
          matches(item, filter) &&
          `${displayName(item.name)} ${item.url}`.toLowerCase().includes(words),
      )
      .sort(sorters[sortOrder]);
  }, [items, filter, query, sortOrder]);

  const counts = useMemo(
    () =>
      Object.fromEntries(
        [...libraryFilters, ...categories].map((name) => [
          name,
          items.filter((item) => matches(item, name)).length,
        ]),
      ),
    [items],
  );

  return { filter, setFilter, query, setQuery, sortOrder, setSortOrder, visible, counts };
}
