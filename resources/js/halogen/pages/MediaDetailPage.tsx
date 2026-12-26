import View from '@/features/dashboard/media-providers/[kind]/[id]/page';
import { useParams } from '@/lib/navigation';
import RouterPageShell from '../RouterPageShell';

export default function MediaDetailPage() {
    const params = useParams<{ kind?: string; id?: string }>();
    const kind = typeof params.kind === 'string' ? params.kind : '';
    const id = typeof params.id === 'string' ? params.id : '';
    return (
        <RouterPageShell>
            <View key={`${kind}:${id}`} />
        </RouterPageShell>
    );
}
