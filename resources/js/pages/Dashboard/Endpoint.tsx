import EndpointPageClient from '@/features/dashboard/endpoint/EndpointPageClient';

export default function Endpoint({ machineId = 'local' }: { machineId?: string }) {
    return <EndpointPageClient machineId={machineId} />;
}
