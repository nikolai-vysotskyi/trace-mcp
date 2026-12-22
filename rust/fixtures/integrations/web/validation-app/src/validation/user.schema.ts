import { z } from 'zod';

export const userSchema = z.object({
  name: z.string(),
  age: z.number().optional(),
  nickname: z.string().nullable(),
});
