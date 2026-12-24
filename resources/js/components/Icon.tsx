export default function Icon({
    name,
    filled = false,
    className = '',
}: {
    name: string;
    filled?: boolean;
    className?: string;
}) {
    return (
        <span
            aria-hidden="true"
            className={`material-symbols-outlined select-none ${filled ? 'fill-1' : ''} ${className}`}
        >
            {name}
        </span>
    );
}
