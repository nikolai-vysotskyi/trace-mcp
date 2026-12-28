<?php

namespace App\Http\Controllers;

use App\Models\EventTicket;
use App\Models\User;
use Illuminate\Http\Request;

class TicketController extends Controller
{
    public function index(Request $request)
    {
        $user = $request->user();
        $tickets = EventTicket::query()
            ->whereHas('event', function ($query) use ($user) {
                $query->where('user_id', $user->id);
            })
            ->get();

        return $tickets->map(function (EventTicket $ticket) use ($user) {
            $visible = $this->userHasTicketAccess($user, $ticket);
            return [
                'id' => $ticket->id,
                'email' => $visible ? $ticket->contactEmail() : $this->maskContact($ticket->contactEmail()),
                'name' => $this->formatUserName($ticket->name),
                'access_source' => $this->accessSource($user, $ticket),
            ];
        });
    }

    public function messages(EventTicket $ticket)
    {
        $user = auth()->user();
        if (! $this->userHasTicketAccess($user, $ticket)) {
            abort(403);
        }
        return $ticket->messages()->latest()->get();
    }

    public function userHasTicketAccess(User $user, EventTicket $ticket): bool
    {
        return $user->isPaid() || $user->id === $ticket->event->user_id;
    }

    public function accessSource(User $user, EventTicket $ticket): string
    {
        if ($user->isAdmin()) {
            return 'admin';
        }
        if ($this->userHasTicketAccess($user, $ticket)) {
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
