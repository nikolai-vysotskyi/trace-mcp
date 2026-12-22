import mongoose from 'mongoose';

// biome-ignore format: Mongoose plugin's Schema regex expects `}, { ... })` on the call line
const userSchema = new mongoose.Schema({
  name: { type: String, required: true },
  email: { type: String, unique: true },
  posts: [{ type: mongoose.Schema.Types.ObjectId, ref: 'Post' }],
}, { timestamps: true, collection: 'users' });

userSchema.virtual('displayName');
userSchema.methods.greet = function () {};
userSchema.statics.findByEmail = function () {};
userSchema.pre('save', function () {});

export const User = mongoose.model('User', userSchema);
