import { toast } from "@/ui";

// A `.catch` handler that shows the failure as an error toast.
export const toastError = (title: string) => (err: unknown) => {
    toast.error(title, { description: String(err) });
};
