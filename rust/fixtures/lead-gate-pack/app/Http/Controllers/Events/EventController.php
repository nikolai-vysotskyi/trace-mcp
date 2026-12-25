<?php

namespace App\Http\Controllers\Events;

use App\Http\Controllers\Controller;
use App\Models\Events\Event;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Request;

class EventController extends Controller
{
    public function index(Request $request): JsonResponse
    {
        $events = Event::published()
            ->upcoming()
            ->with(['city', 'likes'])
            ->orderBy('starts_at')
            ->paginate(20);

        return response()->json($events);
    }

    public function show(Event $event): JsonResponse
    {
        return response()->json($event->load(['city', 'likes']));
    }

    public function store(Request $request): JsonResponse
    {
        $data = $request->validate([
            'name' => ['required', 'string', 'max:255'],
            'city_id' => ['required', 'integer'],
            'starts_at' => ['required', 'date'],
        ]);

        $event = Event::create([
            'name' => $data['name'],
            'city_id' => $data['city_id'],
            'starts_at' => $data['starts_at'],
            'user_id' => $request->user()->id,
            'status' => 0,
        ]);

        return response()->json($event, 201);
    }
}
