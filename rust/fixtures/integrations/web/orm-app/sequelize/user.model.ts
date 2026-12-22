import { DataTypes } from 'sequelize';

export class User extends Model {}

User.init(
  {
    id: { type: DataTypes.INTEGER, primaryKey: true, autoIncrement: true },
    email: { type: DataTypes.STRING, allowNull: false, unique: true },
  },
  { tableName: 'users', timestamps: true },
);

User.hasMany(models.Post, { foreignKey: 'authorId', as: 'posts' });
