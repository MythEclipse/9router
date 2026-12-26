import View from '@/features/dashboard/media-providers/combo/[id]/page';
import { useParams } from '@/lib/navigation';
import RouterPageShell from '../RouterPageShell';

export default function MediaComboPage() {
    const params = useParams<{ id?: string }>();
    const id = typeof params.id === 'string' ? params.id : '';
    return (
        <RouterPageShell>
            <View key={id} />
        </RouterPageShell>
    );
}
