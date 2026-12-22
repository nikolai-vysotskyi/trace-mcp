import mongoose from 'mongoose';

// biome-ignore format: Mongoose plugin's Schema regex expects `}, { ... })` on the call line
const postSchema = new mongoose.Schema({
  title: { type: String, required: true },
  author: { type: mongoose.Schema.Types.ObjectId, ref: 'User' },
}, { collection: 'posts' });

export const Post = mongoose.model('Post', postSchema);
