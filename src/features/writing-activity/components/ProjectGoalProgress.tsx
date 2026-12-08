/**
 * [INPUT]: 依赖 React 运行时、写作活动模块、shared 公共契约
 * [OUTPUT]: 对外提供只物化一次项目目标计数的 ProjectGoalProgress
 * [POS]: 写作活动 feature 的项目进度投影，在可见 rail 中消费项目事实但不重复扫描正文
 * [PROTOCOL]: 变更时更新此头部，然后检查 AGENTS.md
 */
import { memo, type CSSProperties } from "react";
import { normalizeProjectGoal, projectGoalProgressForValue, projectGoalValue } from "@/features/writing-activity/model/writingGoals";
import type { WritingProject } from "@/shared/types";

export const ProjectGoalProgress = memo(function ProjectGoalProgress({ project }: { project: WritingProject }) {
  const goal = normalizeProjectGoal(project);
  if (!goal.enabled) return null;

  const currentValue = projectGoalValue(project);
  const progress = projectGoalProgressForValue(goal, currentValue);
  const unit = goal.unit === "articles" ? "篇" : "字";
  const label = goal.unit === "articles" ? "文章进度" : "字数进度";
  const progressDescription = `${currentValue.toLocaleString()} / ${goal.target.toLocaleString()} ${unit}`;
  const progressStyle = { "--project-goal-progress": `${progress}%` } as CSSProperties;

  return (
    <div
      className="project-goal-progress mb-2"
      role="progressbar"
      tabIndex={0}
      aria-label={`项目${label}：${progressDescription}，已完成 ${progress}%`}
      aria-valuemin={0}
      aria-valuemax={100}
      aria-valuenow={progress}
      style={progressStyle}
    >
      <div className="project-goal-progress-header">
        <span className="project-goal-progress-title">项目目标</span>
        <span className="project-goal-progress-value">{progress}%</span>
      </div>
      <div className="project-goal-progress-metrics">
        <span>当前</span>
        <strong>
          {currentValue.toLocaleString()} {unit}
        </strong>
        <span>目标</span>
        <strong>
          {goal.target.toLocaleString()} {unit}
        </strong>
      </div>
      <div className="project-goal-progress-track">
        <div className="project-goal-progress-fill" />
      </div>
    </div>
  );
});
