import { DataTypes } from 'sequelize';

export class Post extends Model {}

Post.init(
  {
    id: { type: DataTypes.INTEGER, primaryKey: true, autoIncrement: true },
    title: { type: DataTypes.STRING, allowNull: false },
  },
  { tableName: 'posts' },
);

Post.belongsTo(models.User, { foreignKey: 'authorId', as: 'author' });
