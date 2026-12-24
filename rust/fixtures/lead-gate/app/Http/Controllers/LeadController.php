<?php

namespace App\Http\Controllers;

use App\Models\EventLead;
use App\Models\User;
use Illuminate\Http\Request;

class LeadController extends Controller
{
    public function index(Request $request)
    {
        $user = $request->user();
        $leads = EventLead::query()
            ->whereHas('event', function ($query) use ($user) {
                $query->where('user_id', $user->id);
            })
            ->get();

        return $leads->map(function (EventLead $lead) use ($user) {
            $visible = $this->userHasLeadAccess($user, $lead);
            return [
                'id' => $lead->id,
                'email' => $visible ? $lead->contactEmail() : $this->maskContact($lead->contactEmail()),
                'name' => $this->formatUserName($lead->name),
                'access_reason' => $this->accessReason($user, $lead),
            ];
        });
    }

    public function messages(EventLead $lead)
    {
        $user = auth()->user();
        if (! $this->userHasLeadAccess($user, $lead)) {
            abort(403);
        }
        return $lead->messages()->latest()->get();
    }

    public function userHasLeadAccess(User $user, EventLead $lead): bool
    {
        return $user->isPaid() || $user->id === $lead->event->user_id;
    }

    public function accessReason(User $user, EventLead $lead): string
    {
        if ($user->isAdmin()) {
            return 'admin';
        }
        if ($this->userHasLeadAccess($user, $lead)) {
            return 'subscription';
        }
        return 'none';
    }

    public function formatUserName(?string $name): string
    {
        $name = trim((string) $name);
        return $name === '' ? 'Гость' : $name;
    }

    public function maskContact(?string $contact): string
    {
        if (! $contact) {
            return '';
        }
        return substr($contact, 0, 2) . '***';
    }
}
