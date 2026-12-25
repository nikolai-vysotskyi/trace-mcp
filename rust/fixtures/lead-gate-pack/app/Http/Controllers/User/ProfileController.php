<?php

namespace App\Http\Controllers\User;

use App\Http\Controllers\Controller;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Request;

class ProfileController extends Controller
{
    public function show(Request $request): JsonResponse
    {
        return response()->json($request->user()->profileData());
    }

    public function update(Request $request): JsonResponse
    {
        $data = $request->validate([
            'display_name' => ['nullable', 'string', 'max:120'],
            'real_name' => ['nullable', 'string', 'max:120'],
            'avatar' => ['nullable', 'string', 'max:255'],
        ]);

        $request->user()->update($data);

        return response()->json($request->user()->profileData());
    }

    public function subscription(Request $request): JsonResponse
    {
        return response()->json([
            'is_paid' => $request->user()->computeIsPaid(),
            'subscription' => $request->user()->computeSubscriptionData(),
            'payment_status' => $request->user()->getPaymentStatus(),
        ]);
    }
}
