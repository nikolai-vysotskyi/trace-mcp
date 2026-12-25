<?php

namespace App\Http\Controllers\Leads;

use App\Http\Controllers\Controller;
use App\Mail\NewLeadMail;
use App\Mail\NewLeadMessageMail;
use App\Models\Events\Event;
use App\Models\Events\EventLead;
use App\Models\Events\LeadMessage;
use App\Models\User\User;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Request;
use Illuminate\Support\Facades\DB;
use Illuminate\Support\Facades\Mail;

class LeadController extends Controller
{
    /**
     * Получить все лиды для текущего организатора
     * (свои мероприятия + мероприятия своих каналов).
     */
    public function index(Request $request): JsonResponse
    {
        $user = auth()->user();
        $hasAccess = $this->userHasLeadAccess($user);

        // Получаем все ID мероприятий пользователя одним запросом
        $allEventIds = $this->getUserEventIds($user);

        // Получаем лиды с пагинацией
        $leads = EventLead::whereIn('event_id', $allEventIds)
            ->with([
                'user:id,display_name,real_name,avatar',
                'event:id,name,short_hash,slug,city_id',
                'event.city:id,slug,name',
                'latestMessage',
            ])
            ->withCount(['messages', 'unreadMessagesForOrganizer as unread_count'])
            ->orderByDesc('created_at')
            ->paginate(20);

        $leads->getCollection()->transform(function ($lead) use ($hasAccess) {
            $userData = ($hasAccess && $lead->user) ? [
                'id' => $lead->user->id,
                'display_name' => $lead->user->display_name,
                'real_name' => $lead->user->real_name,
                'avatar' => $lead->user->avatar,
            ] : null;

            $latestMessage = ($hasAccess && $lead->latestMessage) ? [
                'message' => mb_substr($lead->latestMessage->message, 0, 100),
                'is_system' => $lead->latestMessage->is_system,
                'is_mine' => $lead->latestMessage->sender_id !== $lead->user_id,
                'created_at' => $lead->latestMessage->created_at,
            ] : null;

            return [
                'id' => $lead->id,
                'source' => $lead->source,
                'source_label' => $lead->source_label,
                'is_read' => $lead->is_read,
                'unread_count' => $lead->unread_count ?? 0,
                'messages_count' => $lead->messages_count ?? 0,
                'user' => $userData,
                'latest_message' => $latestMessage,
                'event' => [
                    'id' => $lead->event->id,
                    'name' => $lead->event->name,
                    'short_hash' => $lead->event->short_hash,
                    'url' => "/{$lead->event->city->slug}/events/{$lead->event->slug}--{$lead->event->short_hash}",
                ],
                'created_at' => $lead->created_at,
            ];
        });

        $response = $leads->toArray();
        $response['requires_subscription'] = !$hasAccess;

        return response()->json($response);
    }

    public function unreadCount(): JsonResponse
    {
        $user = auth()->user();
        $allEventIds = $this->getUserEventIds($user);

        $count = EventLead::whereIn('event_id', $allEventIds)
            ->where('is_read', false)
            ->count();

        return response()->json(['unread' => $count]);
    }

    public function messages(int $leadId): JsonResponse
    {
        $user = auth()->user();

        if (!$this->userHasLeadAccess($user)) {
            return response()->json([
                'error' => 'Для просмотра заявок необходима активная подписка',
                'requires_subscription' => true,
            ], 403);
        }

        $lead = $this->getLeadForOrganizer($leadId, $user);

        if (!$lead) {
            return response()->json(['error' => 'Лид не найден'], 404);
        }

        $lead->markAsRead();

        LeadMessage::where('event_lead_id', $leadId)
            ->where('sender_id', $lead->user_id)
            ->where('is_read', false)
            ->update(['is_read' => true]);

        $messages = LeadMessage::where('event_lead_id', $leadId)
            ->orderBy('created_at')
            ->get()
            ->map(function ($message) use ($user) {
                return [
                    'id' => $message->id,
                    'message' => $message->message,
                    'is_system' => $message->is_system,
                    'is_mine' => $message->sender_id !== $user->id,
                    'is_read' => $message->is_read,
                    'created_at' => $message->created_at,
                ];
            });

        return response()->json([
            'lead' => [
                'id' => $lead->id,
                'user' => [
                    'id' => $lead->user->id,
                    'name' => $this->formatUserName($lead->user),
                    'avatar' => $lead->user->avatar,
                ],
                'event' => [
                    'id' => $lead->event->id,
                    'name' => $lead->event->name,
                ],
                'source_label' => $lead->source_label,
            ],
            'messages' => $messages,
        ]);
    }

    public function sendMessage(Request $request, int $leadId): JsonResponse
    {
        $user = auth()->user();

        $data = $request->validate([
            'message' => ['required', 'string', 'max:4000'],
        ]);

        if (!$this->userHasLeadAccess($user)) {
            return response()->json([
                'error' => 'Для ответа на заявку необходима активная подписка',
                'requires_subscription' => true,
            ], 403);
        }

        $lead = $this->getLeadForOrganizer($leadId, $user);

        if (!$lead) {
            return response()->json(['error' => 'Лид не найден'], 404);
        }

        $message = LeadMessage::create([
            'event_lead_id' => $lead->id,
            'sender_id' => $user->id,
            'message' => $data['message'],
            'is_system' => false,
            'is_read' => false,
        ]);

        $this->notifyUserAboutMessage($lead, $message);

        return response()->json([
            'message' => [
                'id' => $message->id,
                'message' => $message->message,
                'is_mine' => true,
                'created_at' => $message->created_at,
            ],
        ]);
    }

    public function createLead(Request $request, string $shortHash): JsonResponse
    {
        $user = auth()->user();

        $data = $request->validate([
            'message' => ['nullable', 'string', 'max:4000'],
            'source' => ['nullable', 'string', 'max:64'],
        ]);

        $event = Event::where('short_hash', $shortHash)->first();

        if (!$event) {
            return response()->json(['error' => 'Мероприятие не найдено'], 404);
        }

        if ($event->user_id === $user->id) {
            return response()->json(['error' => 'Нельзя оставить заявку на своё мероприятие'], 422);
        }

        try {
            $lead = DB::transaction(function () use ($event, $user, $request, $data) {
                $existingLead = EventLead::where('event_id', $event->id)
                    ->where('user_id', $user->id)
                    ->first();

                if ($existingLead) {
                    $existingLead->update([
                        'source' => $data['source'] ?? $existingLead->source,
                        'is_read' => false,
                    ]);

                    return $existingLead;
                }

                $lead = EventLead::create([
                    'event_id' => $event->id,
                    'user_id' => $user->id,
                    'source' => $data['source'] ?? EventLead::SOURCE_CONTACTS,
                    'is_read' => false,
                ]);

                return $lead;
            });
        } catch (\Throwable $e) {
            report($e);

            return response()->json(['error' => 'Не удалось сохранить заявку'], 500);
        }

        if (!empty($data['message'])) {
            LeadMessage::create([
                'event_lead_id' => $lead->id,
                'sender_id' => $user->id,
                'message' => $data['message'],
                'is_system' => false,
                'is_read' => false,
            ]);
        }

        $this->notifyOrganizerAboutLead($event, $lead, $user);

        if ($request->boolean('subscribe', false)) {
            $event->watchers()->firstOrCreate(['user_id' => $user->id]);
        }

        return response()->json([
            'lead' => [
                'id' => $lead->id,
                'event_id' => $lead->event_id,
                'source' => $lead->source,
                'source_label' => $lead->source_label,
            ],
        ], 201);
    }

    public function createLeadWithMessage(Request $request, string $shortHash): JsonResponse
    {
        $user = auth()->user();

        $data = $request->validate([
            'message' => ['required', 'string', 'max:4000'],
            'source' => ['nullable', 'string', 'max:64'],
        ]);

        $event = Event::where('short_hash', $shortHash)->first();

        if (!$event) {
            return response()->json(['error' => 'Мероприятие не найдено'], 404);
        }

        if ($event->user_id === $user->id) {
            return response()->json(['error' => 'Нельзя оставить заявку на своё мероприятие'], 422);
        }

        try {
            $lead = DB::transaction(function () use ($event, $user, $request, $data) {
                $existingLead = EventLead::where('event_id', $event->id)
                    ->where('user_id', $user->id)
                    ->first();

                if (!$existingLead) {
                    $existingLead = EventLead::create([
                        'event_id' => $event->id,
                        'user_id' => $user->id,
                        'source' => $data['source'] ?? EventLead::SOURCE_CONTACTS,
                        'is_read' => false,
                    ]);
                }

                LeadMessage::create([
                    'event_lead_id' => $existingLead->id,
                    'sender_id' => $user->id,
                    'message' => $data['message'],
                    'is_system' => false,
                    'is_read' => false,
                ]);

                return $existingLead;
            });
        } catch (\Throwable $e) {
            report($e);

            return response()->json(['error' => 'Не удалось сохранить сообщение'], 500);
        }

        $this->notifyOrganizerAboutLead($event, $lead, $user);

        return response()->json([
            'lead' => [
                'id' => $lead->id,
                'event_id' => $lead->event_id,
                'source' => $lead->source,
            ],
        ], 201);
    }

    /**
     * Контактные данные лида открываются только платному организатору:
     * активная подписка или VIP-флаг (pixels).
     */
    private function userHasLeadAccess(User $user): bool
    {
        $user->loadMissing([
            'subscriptions' => function ($q) {
                $q->where('end_date', '>', now());
            },
        ]);
        $user->loadCount('pixels');

        return $user->computeIsPaid();
    }

    private function getUserEventIds(User $user): array
    {
        return Event::where('user_id', $user->id)
            ->orWhereIn('channel_id', function ($q) use ($user) {
                $q->select('id')->from('channels')->where('user_id', $user->id);
            })
            ->pluck('id')
            ->toArray();
    }

    private function getLeadForOrganizer(int $leadId, User $user): ?EventLead
    {
        $allEventIds = $this->getUserEventIds($user);

        return EventLead::where('id', $leadId)
            ->whereIn('event_id', $allEventIds)
            ->with(['user', 'event.city', 'latestMessage'])
            ->first();
    }

    private function formatUserName(User $user): string
    {
        $name = $user->display_name ?? $user->real_name ?? 'Пользователь';
        $parts = explode(' ', trim($name));

        if (count($parts) >= 2) {
            return $parts[0] . ' ' . mb_substr($parts[1], 0, 1) . '.';
        }

        return $parts[0];
    }

    private function notifyOrganizerAboutLead(Event $event, EventLead $lead, User $leadUser): void
    {
        $organizer = $event->user;

        if (!$organizer || !$organizer->email) {
            return;
        }

        try {
            Mail::to($organizer->email)->send(new NewLeadMail($event, $lead, $leadUser));
        } catch (\Throwable $e) {
            report($e);
        }
    }

    private function notifyUserAboutMessage(EventLead $lead, LeadMessage $message): void
    {
        $leadUser = $lead->user;

        if (!$leadUser || !$leadUser->email) {
            return;
        }

        try {
            Mail::to($leadUser->email)->send(new NewLeadMessageMail($lead, $message));
        } catch (\Throwable $e) {
            report($e);
        }
    }

    public function myChats(): JsonResponse
    {
        $user = auth()->user();

        $leads = EventLead::where('user_id', $user->id)
            ->whereHas('event', function ($q) use ($user) {
                $q->where('user_id', $user->id)
                    ->orWhereHas('channel', function ($q2) use ($user) {
                        $q2->where('user_id', $user->id);
                    });
            })
            ->with(['event.city', 'latestMessage'])
            ->withCount(['messages', 'unreadMessagesForOrganizer as unread_count'])
            ->orderByDesc('updated_at')
            ->paginate(20);

        $leads->getCollection()->transform(function ($lead) {
            return [
                'id' => $lead->id,
                'event' => [
                    'id' => $lead->event->id,
                    'name' => $lead->event->name,
                    'short_hash' => $lead->event->short_hash,
                    'city' => $lead->event->city?->name,
                ],
                'latest_message' => $lead->latestMessage ? [
                    'message' => mb_substr($lead->latestMessage->message, 0, 100),
                    'created_at' => $lead->latestMessage->created_at,
                ] : null,
                'messages_count' => $lead->messages_count ?? 0,
                'unread_count' => $lead->unread_count ?? 0,
            ];
        });

        return response()->json($leads);
    }

    public function myChatsUnreadCount(): JsonResponse
    {
        $user = auth()->user();

        $count = LeadMessage::whereHas('lead', function ($q) use ($user) {
            $q->where('user_id', $user->id)
                ->whereHas('event', function ($q2) use ($user) {
                    $q2->where('user_id', $user->id);
                });
        })
            ->where('is_read', false)
            ->where('sender_id', '!=', $user->id)
            ->count();

        return response()->json(['unread' => $count]);
    }

    public function myChatMessages(int $leadId): JsonResponse
    {
        $user = auth()->user();

        $lead = EventLead::where('id', $leadId)
            ->where('user_id', $user->id)
            ->with(['event.city'])
            ->first();

        if (!$lead) {
            return response()->json(['error' => 'Чат не найден'], 404);
        }

        LeadMessage::where('event_lead_id', $lead->id)
            ->where('sender_id', '!=', $user->id)
            ->where('is_read', false)
            ->update(['is_read' => true]);

        $messages = LeadMessage::where('event_lead_id', $lead->id)
            ->orderBy('created_at')
            ->get()
            ->map(function ($message) use ($user) {
                return [
                    'id' => $message->id,
                    'message' => $message->message,
                    'is_system' => $message->is_system,
                    'is_mine' => $message->sender_id === $user->id,
                    'is_read' => $message->is_read,
                    'created_at' => $message->created_at,
                ];
            });

        return response()->json([
            'lead' => [
                'id' => $lead->id,
                'event' => [
                    'id' => $lead->event->id,
                    'name' => $lead->event->name,
                    'city' => $lead->event->city?->name,
                ],
                'source_label' => $lead->source_label,
            ],
            'messages' => $messages,
        ]);
    }

    public function sendMessageToOrganizer(Request $request, int $leadId): JsonResponse
    {
        $user = auth()->user();

        $data = $request->validate([
            'message' => ['required', 'string', 'max:4000'],
        ]);

        $lead = EventLead::where('id', $leadId)
            ->where('user_id', $user->id)
            ->with(['event', 'latestMessage'])
            ->first();

        if (!$lead) {
            return response()->json(['error' => 'Чат не найден'], 404);
        }

        $message = LeadMessage::create([
            'event_lead_id' => $lead->id,
            'sender_id' => $user->id,
            'message' => $data['message'],
            'is_system' => false,
            'is_read' => false,
        ]);

        $this->notifyOrganizerAboutReply($lead, $message);

        return response()->json([
            'message' => [
                'id' => $message->id,
                'message' => $message->message,
                'is_mine' => true,
                'created_at' => $message->created_at,
            ],
        ]);
    }

    private function notifyOrganizerAboutReply(EventLead $lead, LeadMessage $message): void
    {
        $organizer = $lead->event?->user;

        if (!$organizer || !$organizer->email) {
            return;
        }

        try {
            Mail::to($organizer->email)->send(new NewLeadMessageMail($lead, $message));
        } catch (\Throwable $e) {
            report($e);
        }
    }

    private function serializeLeadSummary(EventLead $lead, bool $hasAccess): array
    {
        $userData = ($hasAccess && $lead->user) ? [
            'id' => $lead->user->id,
            'display_name' => $lead->user->display_name,
            'real_name' => $lead->user->real_name,
            'avatar' => $lead->user->avatar,
        ] : null;

        $latestMessage = ($hasAccess && $lead->latestMessage) ? [
            'message' => mb_substr($lead->latestMessage->message, 0, 100),
            'is_system' => $lead->latestMessage->is_system,
            'is_mine' => $lead->latestMessage->sender_id !== $lead->user_id,
            'created_at' => $lead->latestMessage->created_at,
        ] : null;

        return [
            'id' => $lead->id,
            'source' => $lead->source,
            'source_label' => $lead->source_label,
            'is_read' => $lead->is_read,
            'unread_count' => $lead->unread_count ?? 0,
            'messages_count' => $lead->messages_count ?? 0,
            'user' => $userData,
            'latest_message' => $latestMessage,
        ];
    }

    private function serializeMessageRow(LeadMessage $message, int $viewerId): array
    {
        return [
            'id' => $message->id,
            'message' => $message->message,
            'is_system' => $message->is_system,
            'is_mine' => $message->sender_id === $viewerId,
            'is_read' => $message->is_read,
            'created_at' => $message->created_at,
        ];
    }
}
