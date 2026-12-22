import { Entity, PrimaryGeneratedColumn, Column, ManyToOne, Index } from 'typeorm';
import { User } from './User';

@Entity({ tableName: 'posts' })
@Index(['authorId', 'title'])
export class Post {
  @PrimaryGeneratedColumn()
  id: number;

  @Column()
  title: string;

  @Column()
  authorId: number;

  @ManyToOne(
    () => User,
    (user) => user.posts,
  )
  author: User;
}
