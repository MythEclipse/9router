import View from '@/features/dashboard/media-providers/[kind]/page';
import { useParams } from '@/lib/navigation';
import RouterPageShell from '../RouterPageShell';

export default function MediaKindPage() {
    const params = useParams<{ kind?: string }>();
    const kind = typeof params.kind === 'string' ? params.kind : '';
    return (
        <RouterPageShell>
            <View key={kind} />
        </RouterPageShell>
    );
}
