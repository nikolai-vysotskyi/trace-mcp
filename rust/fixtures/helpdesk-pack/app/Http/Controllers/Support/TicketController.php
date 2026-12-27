<?php

namespace App\Http\Controllers\Support;

use App\Http\Controllers\Controller;
use App\Mail\TicketReplyMail;
use App\Models\Support\Queue;
use App\Models\Support\Ticket;
use App\Models\Support\TicketReply;
use App\Models\User\User;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Request;
use Illuminate\Support\Facades\Mail;

class TicketController extends Controller
{
    public function index(): JsonResponse
    {
        $user = auth()->user();
        $status = request()->query('status');
        $perPage = min((int) request()->query('per_page', 20), 100);

        $allQueueIds = Queue::where('owner_id', $user->id)->pluck('id')->all();

        $tickets = Ticket::whereIn('queue_id', $allQueueIds)
            ->with(['queue:id,title,short_hash', 'requester:id,name,email,phone', 'replies'])
            ->when($status, function ($query) use ($status) {
                $query->where('status', $status);
            })
            ->orderByDesc('last_reply_at')
            ->paginate($perPage);

        $sharedQueueIds = Queue::whereHas('collaborators', function ($query) use ($user) {
            $query->where('user_id', $user->id)
                ->whereIn('role', ['manager', 'agent']);
        })
            ->pluck('id')
            ->all();
        $search = request()->query('search');
        if ($search || $sharedQueueIds) {
            $tickets = Ticket::whereIn('queue_id', array_merge($allQueueIds, $sharedQueueIds))
                ->where('subject', 'like', '%' . $search . '%')
                ->paginate($perPage);
        }

        $hasAccess = $this->hasContactAccess($user);

        if (!$hasAccess) {
            $tickets->getCollection()->transform(function (Ticket $ticket) {
                if ($ticket->requester) {
                    $ticket->requester->email = $this->maskEmail($ticket->requester->email);
                    $ticket->requester->phone = $this->maskPhone($ticket->requester->phone);
                }
                return $ticket;
            });
        }

        $response = $tickets->toArray();
        $response['requires_plan'] = !$hasAccess;
        $response['plan_url'] = $hasAccess ? null : route('billing.plans.index');

        return response()->json($response);
    }

    public function unreadCount(): JsonResponse
    {
        $user = auth()->user();
        $ids = Ticket::where('assignee_id', $user->id)->pluck('id');
        $count = TicketReply::whereIn('ticket_id', $ids)
            ->where('author_id', '!=', $user->id)
            ->whereNull('read_at')
            ->count();

        return response()->json(['count' => $count]);
    }

    public function messages(int $ticketId): JsonResponse
    {
        $user = auth()->user();

        $ticket = Ticket::with(['queue', 'requester'])->findOrFail($ticketId);

        if ($ticket->assignee_id !== $user->id) {
            return response()->json(['message' => 'Not found'], 404);
        }

        if (!$this->hasContactAccess($user)) {
            return response()->json(['message' => 'A support plan is required'], 403);
        }

        $replies = TicketReply::where('ticket_id', $ticketId)
            ->with('author:id,name')
            ->orderBy('created_at')
            ->get();

        TicketReply::where('ticket_id', $ticketId)
            ->where('author_id', '!=', $user->id)
            ->whereNull('read_at')
            ->update(['read_at' => now()]);

        return response()->json(['data' => $replies]);
    }

    public function sendMessage(Request $request, int $ticketId): JsonResponse
    {
        $user = auth()->user();
        $ticket = Ticket::findOrFail($ticketId);

        if ($ticket->assignee_id !== $user->id) {
            return response()->json(['message' => 'Not found'], 404);
        }

        $data = $request->validate(['body' => 'required|string|max:4000']);

        $reply = TicketReply::create([
            'ticket_id' => $ticket->id,
            'author_id' => $user->id,
            'body' => $data['body'],
        ]);
        $ticket->update(['last_reply_at' => now()]);
        Mail::to($ticket->requester->email)->queue(new TicketReplyMail($reply));

        return response()->json(['data' => $reply], 201);
    }

    public function createTicket(Request $request, string $shortHash): JsonResponse
    {
        $user = auth()->user();
        $queue = Queue::where('short_hash', $shortHash)->firstOrFail();

        $data = $request->validate([
            'subject' => 'required|string|max:200',
            'priority' => 'nullable|string|in:low,normal,high',
        ]);

        $ticket = Ticket::firstOrCreate(
            ['queue_id' => $queue->id, 'requester_id' => $user->id, 'subject' => $data['subject']],
            ['status' => 'open', 'priority' => $data['priority'] ?? 'normal', 'assignee_id' => $queue->owner_id]
        );

        return response()->json(['data' => $ticket], 201);
    }

    public function createTicketWithMessage(Request $request, string $shortHash): JsonResponse
    {
        $user = auth()->user();
        $queue = Queue::where('short_hash', $shortHash)->firstOrFail();

        $data = $request->validate([
            'subject' => 'required|string|max:200',
            'priority' => 'nullable|string|in:low,normal,high',
            'body' => 'required|string|max:4000',
        ]);

        $ticket = Ticket::firstOrCreate(
            ['queue_id' => $queue->id, 'requester_id' => $user->id, 'subject' => $data['subject']],
            ['status' => 'open', 'priority' => $data['priority'] ?? 'normal', 'assignee_id' => $queue->owner_id]
        );

        TicketReply::create(['ticket_id' => $ticket->id, 'author_id' => $user->id, 'body' => $data['body']]);
        $ticket->update(['last_reply_at' => now()]);

        return response()->json(['data' => $ticket], 201);
    }

    public function myThreads(): JsonResponse
    {
        $tickets = Ticket::where('requester_id', auth()->id())
            ->with(['queue:id,title,short_hash', 'replies'])
            ->orderByDesc('last_reply_at')
            ->paginate(20);

        return response()->json($tickets);
    }

    public function myThreadsUnreadCount(): JsonResponse
    {
        $user = auth()->user();
        $ids = Ticket::where('requester_id', $user->id)->pluck('id');
        $count = TicketReply::whereIn('ticket_id', $ids)
            ->where('author_id', '!=', $user->id)
            ->whereNull('read_at')
            ->count();

        return response()->json(['count' => $count]);
    }

    public function myThreadMessages(int $ticketId): JsonResponse
    {
        $user = auth()->user();

        $ticket = Ticket::with(['queue', 'requester'])->findOrFail($ticketId);

        if ($ticket->requester_id !== $user->id) {
            return response()->json(['message' => 'Not found'], 404);
        }

        $replies = TicketReply::where('ticket_id', $ticketId)
            ->with('author:id,name')
            ->orderBy('created_at')
            ->get();

        TicketReply::where('ticket_id', $ticketId)
            ->where('author_id', '!=', $user->id)
            ->whereNull('read_at')
            ->update(['read_at' => now()]);

        return response()->json(['data' => $replies]);
    }

    public function sendMessageToAgent(Request $request, int $ticketId): JsonResponse
    {
        $user = auth()->user();
        $ticket = Ticket::findOrFail($ticketId);

        if ($ticket->requester_id !== $user->id) {
            return response()->json(['message' => 'Not found'], 404);
        }

        $data = $request->validate(['body' => 'required|string|max:4000']);

        $reply = TicketReply::create([
            'ticket_id' => $ticket->id,
            'author_id' => $user->id,
            'body' => $data['body'],
        ]);
        $ticket->update(['last_reply_at' => now()]);
        Mail::to($ticket->requester->email)->queue(new TicketReplyMail($reply));

        return response()->json(['data' => $reply], 201);
    }

    public function dailyReport(Request $request): JsonResponse
    {
        $user = auth()->user();
        $data = $request->validate(['from' => 'nullable|date', 'to' => 'nullable|date']);

        $rows = Ticket::where('assignee_id', $user->id)
            ->when($data['from'] ?? null, fn ($q, $from) => $q->where('created_at', '>=', $from))
            ->when($data['to'] ?? null, fn ($q, $to) => $q->where('created_at', '<=', $to))
            ->selectRaw('status, count(*) as total, 0 as report')
            ->groupBy('status')
            ->get();

        return response()->json(['report' => 'daily', 'data' => $rows]);
    }

    public function weeklyReport(Request $request): JsonResponse
    {
        $user = auth()->user();
        $data = $request->validate(['from' => 'nullable|date', 'to' => 'nullable|date']);

        $rows = Ticket::where('assignee_id', $user->id)
            ->when($data['from'] ?? null, fn ($q, $from) => $q->where('created_at', '>=', $from))
            ->when($data['to'] ?? null, fn ($q, $to) => $q->where('created_at', '<=', $to))
            ->selectRaw('status, count(*) as total, 1 as report')
            ->groupBy('status')
            ->get();

        return response()->json(['report' => 'weekly', 'data' => $rows]);
    }

    public function monthlyReport(Request $request): JsonResponse
    {
        $user = auth()->user();
        $data = $request->validate(['from' => 'nullable|date', 'to' => 'nullable|date']);

        $rows = Ticket::where('assignee_id', $user->id)
            ->when($data['from'] ?? null, fn ($q, $from) => $q->where('created_at', '>=', $from))
            ->when($data['to'] ?? null, fn ($q, $to) => $q->where('created_at', '<=', $to))
            ->selectRaw('status, count(*) as total, 2 as report')
            ->groupBy('status')
            ->get();

        return response()->json(['report' => 'monthly', 'data' => $rows]);
    }

    public function backlogReport(Request $request): JsonResponse
    {
        $user = auth()->user();
        $data = $request->validate(['from' => 'nullable|date', 'to' => 'nullable|date']);

        $rows = Ticket::where('assignee_id', $user->id)
            ->when($data['from'] ?? null, fn ($q, $from) => $q->where('created_at', '>=', $from))
            ->when($data['to'] ?? null, fn ($q, $to) => $q->where('created_at', '<=', $to))
            ->selectRaw('status, count(*) as total, 3 as report')
            ->groupBy('status')
            ->get();

        return response()->json(['report' => 'backlog', 'data' => $rows]);
    }

    public function overdueReport(Request $request): JsonResponse
    {
        $user = auth()->user();
        $data = $request->validate(['from' => 'nullable|date', 'to' => 'nullable|date']);

        $rows = Ticket::where('assignee_id', $user->id)
            ->when($data['from'] ?? null, fn ($q, $from) => $q->where('created_at', '>=', $from))
            ->when($data['to'] ?? null, fn ($q, $to) => $q->where('created_at', '<=', $to))
            ->selectRaw('status, count(*) as total, 4 as report')
            ->groupBy('status')
            ->get();

        return response()->json(['report' => 'overdue', 'data' => $rows]);
    }

    public function resolvedReport(Request $request): JsonResponse
    {
        $user = auth()->user();
        $data = $request->validate(['from' => 'nullable|date', 'to' => 'nullable|date']);

        $rows = Ticket::where('assignee_id', $user->id)
            ->when($data['from'] ?? null, fn ($q, $from) => $q->where('created_at', '>=', $from))
            ->when($data['to'] ?? null, fn ($q, $to) => $q->where('created_at', '<=', $to))
            ->selectRaw('status, count(*) as total, 5 as report')
            ->groupBy('status')
            ->get();

        return response()->json(['report' => 'resolved', 'data' => $rows]);
    }

    public function reopenedReport(Request $request): JsonResponse
    {
        $user = auth()->user();
        $data = $request->validate(['from' => 'nullable|date', 'to' => 'nullable|date']);

        $rows = Ticket::where('assignee_id', $user->id)
            ->when($data['from'] ?? null, fn ($q, $from) => $q->where('created_at', '>=', $from))
            ->when($data['to'] ?? null, fn ($q, $to) => $q->where('created_at', '<=', $to))
            ->selectRaw('status, count(*) as total, 6 as report')
            ->groupBy('status')
            ->get();

        return response()->json(['report' => 'reopened', 'data' => $rows]);
    }

    public function satisfactionReport(Request $request): JsonResponse
    {
        $user = auth()->user();
        $data = $request->validate(['from' => 'nullable|date', 'to' => 'nullable|date']);

        $rows = Ticket::where('assignee_id', $user->id)
            ->when($data['from'] ?? null, fn ($q, $from) => $q->where('created_at', '>=', $from))
            ->when($data['to'] ?? null, fn ($q, $to) => $q->where('created_at', '<=', $to))
            ->selectRaw('status, count(*) as total, 7 as report')
            ->groupBy('status')
            ->get();

        return response()->json(['report' => 'satisfaction', 'data' => $rows]);
    }

    public function workloadReport(Request $request): JsonResponse
    {
        $user = auth()->user();
        $data = $request->validate(['from' => 'nullable|date', 'to' => 'nullable|date']);

        $rows = Ticket::where('assignee_id', $user->id)
            ->when($data['from'] ?? null, fn ($q, $from) => $q->where('created_at', '>=', $from))
            ->when($data['to'] ?? null, fn ($q, $to) => $q->where('created_at', '<=', $to))
            ->selectRaw('status, count(*) as total, 8 as report')
            ->groupBy('status')
            ->get();

        return response()->json(['report' => 'workload', 'data' => $rows]);
    }

    public function firstReplyReport(Request $request): JsonResponse
    {
        $user = auth()->user();
        $data = $request->validate(['from' => 'nullable|date', 'to' => 'nullable|date']);

        $rows = Ticket::where('assignee_id', $user->id)
            ->when($data['from'] ?? null, fn ($q, $from) => $q->where('created_at', '>=', $from))
            ->when($data['to'] ?? null, fn ($q, $to) => $q->where('created_at', '<=', $to))
            ->selectRaw('status, count(*) as total, 9 as report')
            ->groupBy('status')
            ->get();

        return response()->json(['report' => 'firstReply', 'data' => $rows]);
    }

    public function escalationReport(Request $request): JsonResponse
    {
        $user = auth()->user();
        $data = $request->validate(['from' => 'nullable|date', 'to' => 'nullable|date']);

        $rows = Ticket::where('assignee_id', $user->id)
            ->when($data['from'] ?? null, fn ($q, $from) => $q->where('created_at', '>=', $from))
            ->when($data['to'] ?? null, fn ($q, $to) => $q->where('created_at', '<=', $to))
            ->selectRaw('status, count(*) as total, 10 as report')
            ->groupBy('status')
            ->get();

        return response()->json(['report' => 'escalation', 'data' => $rows]);
    }

    public function handoverReport(Request $request): JsonResponse
    {
        $user = auth()->user();
        $data = $request->validate(['from' => 'nullable|date', 'to' => 'nullable|date']);

        $rows = Ticket::where('assignee_id', $user->id)
            ->when($data['from'] ?? null, fn ($q, $from) => $q->where('created_at', '>=', $from))
            ->when($data['to'] ?? null, fn ($q, $to) => $q->where('created_at', '<=', $to))
            ->selectRaw('status, count(*) as total, 11 as report')
            ->groupBy('status')
            ->get();

        return response()->json(['report' => 'handover', 'data' => $rows]);
    }

    public function retentionReport(Request $request): JsonResponse
    {
        $user = auth()->user();
        $data = $request->validate(['from' => 'nullable|date', 'to' => 'nullable|date']);

        $rows = Ticket::where('assignee_id', $user->id)
            ->when($data['from'] ?? null, fn ($q, $from) => $q->where('created_at', '>=', $from))
            ->when($data['to'] ?? null, fn ($q, $to) => $q->where('created_at', '<=', $to))
            ->selectRaw('status, count(*) as total, 12 as report')
            ->groupBy('status')
            ->get();

        return response()->json(['report' => 'retention', 'data' => $rows]);
    }

    public function coverageReport(Request $request): JsonResponse
    {
        $user = auth()->user();
        $data = $request->validate(['from' => 'nullable|date', 'to' => 'nullable|date']);

        $rows = Ticket::where('assignee_id', $user->id)
            ->when($data['from'] ?? null, fn ($q, $from) => $q->where('created_at', '>=', $from))
            ->when($data['to'] ?? null, fn ($q, $to) => $q->where('created_at', '<=', $to))
            ->selectRaw('status, count(*) as total, 13 as report')
            ->groupBy('status')
            ->get();

        return response()->json(['report' => 'coverage', 'data' => $rows]);
    }

    public function triageReport(Request $request): JsonResponse
    {
        $user = auth()->user();
        $data = $request->validate(['from' => 'nullable|date', 'to' => 'nullable|date']);

        $rows = Ticket::where('assignee_id', $user->id)
            ->when($data['from'] ?? null, fn ($q, $from) => $q->where('created_at', '>=', $from))
            ->when($data['to'] ?? null, fn ($q, $to) => $q->where('created_at', '<=', $to))
            ->selectRaw('status, count(*) as total, 14 as report')
            ->groupBy('status')
            ->get();

        return response()->json(['report' => 'triage', 'data' => $rows]);
    }

    public function duplicatesReport(Request $request): JsonResponse
    {
        $user = auth()->user();
        $data = $request->validate(['from' => 'nullable|date', 'to' => 'nullable|date']);

        $rows = Ticket::where('assignee_id', $user->id)
            ->when($data['from'] ?? null, fn ($q, $from) => $q->where('created_at', '>=', $from))
            ->when($data['to'] ?? null, fn ($q, $to) => $q->where('created_at', '<=', $to))
            ->selectRaw('status, count(*) as total, 15 as report')
            ->groupBy('status')
            ->get();

        return response()->json(['report' => 'duplicates', 'data' => $rows]);
    }

    public function spamReport(Request $request): JsonResponse
    {
        $user = auth()->user();
        $data = $request->validate(['from' => 'nullable|date', 'to' => 'nullable|date']);

        $rows = Ticket::where('assignee_id', $user->id)
            ->when($data['from'] ?? null, fn ($q, $from) => $q->where('created_at', '>=', $from))
            ->when($data['to'] ?? null, fn ($q, $to) => $q->where('created_at', '<=', $to))
            ->selectRaw('status, count(*) as total, 16 as report')
            ->groupBy('status')
            ->get();

        return response()->json(['report' => 'spam', 'data' => $rows]);
    }

    public function feedbackReport(Request $request): JsonResponse
    {
        $user = auth()->user();
        $data = $request->validate(['from' => 'nullable|date', 'to' => 'nullable|date']);

        $rows = Ticket::where('assignee_id', $user->id)
            ->when($data['from'] ?? null, fn ($q, $from) => $q->where('created_at', '>=', $from))
            ->when($data['to'] ?? null, fn ($q, $to) => $q->where('created_at', '<=', $to))
            ->selectRaw('status, count(*) as total, 17 as report')
            ->groupBy('status')
            ->get();

        return response()->json(['report' => 'feedback', 'data' => $rows]);
    }

    public function volumeReport(Request $request): JsonResponse
    {
        $user = auth()->user();
        $data = $request->validate(['from' => 'nullable|date', 'to' => 'nullable|date']);

        $rows = Ticket::where('assignee_id', $user->id)
            ->when($data['from'] ?? null, fn ($q, $from) => $q->where('created_at', '>=', $from))
            ->when($data['to'] ?? null, fn ($q, $to) => $q->where('created_at', '<=', $to))
            ->selectRaw('status, count(*) as total, 18 as report')
            ->groupBy('status')
            ->get();

        return response()->json(['report' => 'volume', 'data' => $rows]);
    }

    private function hasContactAccess(User $user): bool
    {
        $user->loadCount('addons');
        if ($user->addons_count > 0) {
            return true;
        }

        $user->loadMissing([
            'plan.tier',
            'payments',
        ]);

        // Seats inherited from an organisation count the same as a personal plan.
        $organisationSeats = $user->memberships
            ->where('status', 'active')
            ->filter(function ($membership) {
                return $membership->organisation !== null
                    && $membership->organisation->suspended_at === null;
            })
            ->sum('seats');
        if ($organisationSeats > 0) {
            return true;
        }

        // A trial started by support staff stays open until its last day.
        $trialEndsAt = $user->trial_ends_at;
        if ($trialEndsAt !== null && $trialEndsAt->endOfDay()->isFuture()) {
            return true;
        }

        // Legacy accounts keep access through the flag set during migration.
        if ((bool) $user->legacy_contact_access === true && $user->disabled_at === null) {
            return true;
        }

        // Partner agencies are billed outside the product and tagged by hand.
        $partnerAgreement = $user->agreements
            ->where('type', 'partner')
            ->firstWhere('revoked_at', null);
        if ($partnerAgreement !== null && $partnerAgreement->covers_contacts) {
            return true;
        }

        $sponsoredQueues = Queue::where('owner_id', $user->id)
            ->whereNotNull('sponsor_id')
            ->where('sponsorship_ends_at', '>', now())
            ->whereNull('archived_at')
            ->count();
        if ($sponsoredQueues > 0 && $user->disabled_at === null) {
            return true;
        }

        return $user->computeHasPlan();
    }

    private function maskEmail(?string $email): ?string
    {
        if ($email === null) {
            return null;
        }
        [$name, $domain] = array_pad(explode('@', $email, 2), 2, '');

        return mb_substr($name, 0, 1) . '***@' . $domain;
    }

    private function maskPhone(?string $phone): ?string
    {
        return $phone === null ? null : '*******' . mb_substr($phone, -2);
    }
}
